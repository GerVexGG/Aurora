use serde::Serialize;
#[cfg(test)]
mod tests;
use std::{
    collections::{HashMap, VecDeque},
    io::Read,
    path::{Path, PathBuf},
    sync::{LazyLock, Mutex},
    time::SystemTime,
};

const MAX_LINK_BYTES: u64 = 256 * 1024;
const BATCH_SIZE: usize = 24;
const CACHE_SIZE: usize = 256;

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum RunChange {
    Restore,
    ConfirmActive,
    SaveAndDisable,
    ReuseAndDisable,
    AlreadyDisabled,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RunStep {
    WriteActive,
    Approve,
    RetireCopies,
    SaveCopy,
    RemoveActive,
}

impl RunChange {
    pub(crate) fn apply<E>(self, mut step: impl FnMut(RunStep) -> Result<(), E>) -> Result<(), E> {
        use RunStep::*;
        let steps: &[RunStep] = match self {
            Self::Restore => &[WriteActive, Approve, RetireCopies],
            Self::ConfirmActive => &[Approve, RetireCopies],
            Self::SaveAndDisable => &[SaveCopy, RemoveActive],
            Self::ReuseAndDisable => &[RemoveActive],
            Self::AlreadyDisabled => &[],
        };
        steps.iter().try_for_each(|operation| step(*operation))
    }
}

fn extension(path: &Path, name: &str) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| extension.eq_ignore_ascii_case(name))
}

pub(crate) fn is_shortcut(path: &Path) -> bool {
    extension(path, "lnk")
        || (extension(path, "disabled")
            && path
                .file_stem()
                .is_some_and(|base| extension(Path::new(base), "lnk")))
}

pub(crate) fn shortcut_bytes(path: &Path) -> Option<Vec<u8>> {
    if !is_shortcut(path) {
        return None;
    }
    let file = crate::cleanup_fs::open_indexed_storage_file(path).ok()?;
    let mut bytes = Vec::new();
    file.take(MAX_LINK_BYTES + 1).read_to_end(&mut bytes).ok()?;
    (bytes.len() as u64 <= MAX_LINK_BYTES
        && bytes.get(..20)?
            == [
                0x4c, 0, 0, 0, 1, 0x14, 2, 0, 0, 0, 0, 0, 0xc0, 0, 0, 0, 0, 0, 0, 0x46,
            ])
    .then_some(bytes)
}

#[cfg(windows)]
pub(crate) fn shell_link_path(path: &Path) -> Option<String> {
    use std::os::windows::ffi::OsStrExt;
    use windows::{
        Win32::{
            System::Com::{
                CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
                CoUninitialize, IPersistFile, STGM_READ,
            },
            UI::Shell::{IShellLinkW, SLGP_RAWPATH, ShellLink},
        },
        core::{Interface, PCWSTR},
    };
    let _parents = crate::cleanup_fs::pin_directories(path.parent()?, true).ok()?;
    let file = crate::cleanup_fs::open_indexed_storage_file(path).ok()?;
    if file.metadata().ok()?.len() > MAX_LINK_BYTES {
        return None;
    }
    let resolved = crate::cleanup_fs::final_path(&file).ok()?;
    let wide: Vec<_> = resolved.as_os_str().encode_wide().chain([0]).collect();
    struct Apartment;
    impl Drop for Apartment {
        fn drop(&mut self) {
            unsafe { CoUninitialize() }
        }
    }
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok().ok()?;
        let _apartment = Apartment;
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).ok()?;
        link.cast::<IPersistFile>()
            .ok()?
            .Load(PCWSTR(wide.as_ptr()), STGM_READ)
            .ok()?;
        let mut target = [0u16; 1024];
        link.GetPath(&mut target, std::ptr::null_mut(), SLGP_RAWPATH.0 as u32)
            .ok()?;
        let end = target.iter().position(|&unit| unit == 0)?;
        (end != 0).then(|| String::from_utf16_lossy(&target[..end]))
    }
}

#[cfg(not(windows))]
pub(crate) fn shell_link_path(_: &Path) -> Option<String> {
    None
}

#[cfg(windows)]
pub(crate) fn disabled_exe_icon(wide: &[u16]) -> Option<isize> {
    use windows::{
        Win32::{
            Foundation::{FreeLibrary, HMODULE},
            System::LibraryLoader::{
                EnumResourceNamesW, FindResourceW, LOAD_LIBRARY_AS_DATAFILE,
                LOAD_LIBRARY_AS_IMAGE_RESOURCE, LoadLibraryExW, LoadResource, LockResource,
                SizeofResource,
            },
            UI::WindowsAndMessaging::{
                CreateIconFromResourceEx, LR_DEFAULTCOLOR, LookupIconIdFromDirectoryEx,
            },
        },
        core::{BOOL, PCWSTR},
    };
    fn resource_id(id: u16) -> PCWSTR {
        PCWSTR(std::ptr::without_provenance(usize::from(id)))
    }
    unsafe extern "system" fn first_group(
        module: HMODULE,
        kind: PCWSTR,
        name: PCWSTR,
        output: isize,
    ) -> BOOL {
        let icon = || {
            let data = |name, kind| unsafe {
                let resource = FindResourceW(Some(module), name, kind);
                let count = SizeofResource(Some(module), resource) as usize;
                if !(6..=1024 * 1024).contains(&count) {
                    return None;
                }
                let address = LockResource(LoadResource(Some(module), resource).ok()?);
                (!address.is_null())
                    .then(|| std::slice::from_raw_parts(address.cast::<u8>(), count))
            };
            let group = data(name, kind)?;
            let entries = usize::from(u16::from_le_bytes([group[4], group[5]]));
            if entries == 0 || 6 + entries * 14 > group.len() {
                return None;
            }
            let id = unsafe {
                LookupIconIdFromDirectoryEx(group.as_ptr(), true, 32, 32, LR_DEFAULTCOLOR)
            };
            if id <= 0 || id > u16::MAX.into() {
                return None;
            }
            let image = data(resource_id(id as u16), resource_id(3))?;
            unsafe { CreateIconFromResourceEx(image, true, 0x30000, 32, 32, LR_DEFAULTCOLOR).ok() }
        };
        if let Some(icon) = icon() {
            unsafe { *(output as *mut isize) = icon.0 as isize }
            return BOOL(0);
        }
        BOOL(1)
    }
    let mut icon = 0isize;
    unsafe {
        let module = LoadLibraryExW(
            PCWSTR(wide.as_ptr()),
            None,
            LOAD_LIBRARY_AS_DATAFILE | LOAD_LIBRARY_AS_IMAGE_RESOURCE,
        )
        .ok()?;
        let _ = EnumResourceNamesW(
            Some(module),
            resource_id(14),
            Some(first_group),
            (&mut icon as *mut isize) as isize,
        );
        let _ = FreeLibrary(module);
    }
    (icon != 0).then_some(icon)
}

pub(crate) fn link_path(link: &Path, raw: &str) -> Option<PathBuf> {
    let expanded = crate::expand_environment_path(raw.trim().trim_matches('"'));
    if expanded.is_empty() || expanded.contains('\0') {
        return None;
    }
    let path = PathBuf::from(expanded);
    if path.is_absolute() {
        return Some(path);
    }
    if path.has_root()
        || matches!(
            path.components().next(),
            Some(std::path::Component::Prefix(_))
        )
    {
        return None;
    }
    Some(link.parent()?.join(path))
}

pub(crate) fn link_string(bytes: &[u8], field: u32) -> Option<String> {
    let flags = crate::read_u32(bytes, 20)?;
    let mut offset = 76usize;
    if flags & 1 != 0 {
        let count = u16::from_le_bytes(bytes.get(offset..offset + 2)?.try_into().ok()?);
        offset += 2 + usize::from(count);
    }
    if flags & 2 != 0 {
        offset = offset.checked_add(crate::read_u32(bytes, offset)? as usize)?;
    }
    let unicode = flags & 0x80 != 0;
    for bit in [4, 8, 16, 32, 64] {
        if flags & bit == 0 {
            continue;
        }
        let len = usize::from(u16::from_le_bytes(
            bytes.get(offset..offset + 2)?.try_into().ok()?,
        ));
        offset += 2;
        let end = offset.checked_add(len * if unicode { 2 } else { 1 })?;
        if bit == field {
            let field = bytes.get(offset..end)?;
            return if unicode {
                let units: Vec<_> = field
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .copied()
                    .map(u16::from_le_bytes)
                    .collect();
                String::from_utf16(&units).ok()
            } else {
                Some(String::from_utf8_lossy(field).into_owned())
            };
        }
        offset = end;
    }
    None
}

#[derive(Clone, Default, Serialize)]
pub(crate) struct Visual {
    icon: Option<String>,
    company: Option<String>,
}

#[derive(Eq, Hash, PartialEq)]
struct IconSource {
    path: PathBuf,
    index: i32,
    len: u64,
    modified: SystemTime,
}

#[derive(Default)]
struct VisualCache {
    entries: HashMap<IconSource, Visual>,
    order: VecDeque<IconSource>,
}

impl VisualCache {
    fn load(&mut self, key: IconSource, extract: impl FnOnce() -> Visual) -> Visual {
        if let Some(value) = self.entries.get(&key) {
            return value.clone();
        }
        let value = extract();
        if self.entries.len() >= CACHE_SIZE
            && let Some(oldest) = self.order.pop_front()
        {
            self.entries.remove(&oldest);
        }
        self.order.push_back(IconSource {
            path: key.path.clone(),
            ..key
        });
        self.entries.insert(key, value.clone());
        value
    }
}

static VISUALS: LazyLock<Mutex<VisualCache>> = LazyLock::new(|| Mutex::new(VisualCache::default()));

#[tauri::command]
pub(crate) async fn get_startup_visuals(
    ids: Vec<String>,
) -> Result<HashMap<String, Visual>, String> {
    if ids.len() > BATCH_SIZE {
        return Err("Превышен размер запроса иконок автозагрузки.".into());
    }
    tauri::async_runtime::spawn_blocking(move || {
        let items: HashMap<_, _> = {
            let snapshot = crate::STARTUP_SNAPSHOT
                .lock()
                .map_err(|_| "Список автозагрузки недоступен")?;
            ids.into_iter()
                .filter_map(|id| Some((id.clone(), snapshot.items.get(&id)?.clone())))
                .collect()
        };
        let mut cache = VISUALS
            .lock()
            .map_err(|_| "Иконки автозагрузки недоступны")?;
        Ok(items
            .into_iter()
            .map(|(id, item)| (id, visual(&item, &mut cache)))
            .collect())
    })
    .await
    .map_err(|err| err.to_string())?
}

fn visual(item: &crate::StartupItem, cache: &mut VisualCache) -> Visual {
    if item.phantom || !item.file_exists {
        return Visual::default();
    }
    let command = Path::new(&item.command);
    let clean = Path::new(&item.clean_path);
    let link = if is_shortcut(command) && command.is_absolute() {
        Some(command)
    } else if is_shortcut(clean) {
        Some(clean)
    } else {
        None
    };
    let target = link
        .and_then(crate::shortcut_target)
        .map(PathBuf::from)
        .unwrap_or_else(|| clean.to_path_buf());
    let resolved = load_icon(cache, &target, 0);
    let custom = link.and_then(|link| {
        let bytes = shortcut_bytes(link)?;
        let path = link_path(link, &link_string(&bytes, 64)?)?;
        let index = crate::read_u32(&bytes, 0x38)? as i32;
        load_icon(cache, &path, index).icon
    });
    Visual {
        icon: custom.or(resolved.icon),
        company: resolved.company,
    }
}

#[cfg(windows)]
fn load_icon(cache: &mut VisualCache, path: &Path, index: i32) -> Visual {
    use std::os::windows::ffi::OsStrExt;
    let disabled_exe = extension(path, "disabled")
        && path
            .file_stem()
            .is_some_and(|base| extension(Path::new(base), "exe"));
    let is_exe = extension(path, "exe") || disabled_exe;
    if !is_exe && !extension(path, "dll") && !extension(path, "ico") {
        return Visual::default();
    }
    let load = || {
        let _parents = crate::cleanup_fs::pin_directories(path.parent()?, true).ok()?;
        let file = crate::cleanup_fs::open_indexed_storage_file(path).ok()?;
        let metadata = file.metadata().ok()?;
        let resolved = crate::cleanup_fs::final_path(&file).ok()?;
        let key = IconSource {
            path: resolved.clone(),
            index,
            len: metadata.len(),
            modified: metadata.modified().ok()?,
        };
        Some(cache.load(key, || {
            let wide: Vec<u16> = resolved.as_os_str().encode_wide().chain([0]).collect();
            Visual {
                icon: crate::extract_file_icon_png_base64(
                    resolved.to_str().unwrap_or_default(),
                    Some(index),
                ),
                company: is_exe
                    .then(|| crate::storage_intelligence::pe_metadata::version_info(&wide).company)
                    .flatten(),
            }
        }))
    };
    let mut load = load;
    load().unwrap_or_default()
}

#[cfg(not(windows))]
fn load_icon(_: &mut VisualCache, _: &Path, _: i32) -> Visual {
    Visual::default()
}

pub(crate) fn plan_run<T: PartialEq>(
    active: Option<&T>,
    backup: Option<&T>,
    legacy: Option<&T>,
    enable: bool,
    matches_snapshot: impl FnOnce(&T) -> bool,
) -> Result<RunChange, &'static str> {
    let original = active
        .or(backup)
        .or(legacy)
        .ok_or("Запись автозагрузки и резервная копия отсутствуют. Обновите список.")?;
    if !matches_snapshot(original) {
        return Err("Запись автозагрузки изменена извне. Обновите список.");
    }
    if [backup, legacy]
        .into_iter()
        .flatten()
        .any(|value| value != original)
    {
        return Err(
            "Активная или резервная команда отличается. Данные сохранены. Сверьте команды в Windows перед повтором.",
        );
    }
    Ok(
        match (
            enable,
            active.is_some(),
            backup.is_some() || legacy.is_some(),
        ) {
            (true, false, _) => RunChange::Restore,
            (true, true, _) => RunChange::ConfirmActive,
            (false, true, true) => RunChange::ReuseAndDisable,
            (false, true, false) => RunChange::SaveAndDisable,
            (false, false, _) => RunChange::AlreadyDisabled,
        },
    )
}
