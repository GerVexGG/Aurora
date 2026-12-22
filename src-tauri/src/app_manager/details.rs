use super::{
    error,
    inventory::{Record, local_path, under, windows_sources},
};
use crate::{
    ProcessItem, StartupItem,
    aurora_core::contracts::{Category, Error},
};
use serde::Serialize;
use std::{
    collections::HashSet,
    fs,
    path::{Path, PathBuf},
};

pub(super) fn safe_file(path: &Path) -> Result<fs::File, Error> {
    if !windows_sources::fixed_drive(path) {
        return Err(error(
            "app_remote_path",
            Category::Unsupported,
            "Доступны файлы на локальных фиксированных дисках.",
        ));
    }
    crate::cleanup_fs::open_indexed_storage_file(path).map_err(|e| Error::io("apps", &e))
}
fn same(a: &Path, b: &Path) -> bool {
    a.components()
        .map(|part| part.as_os_str().to_string_lossy().to_lowercase())
        .eq(b
            .components()
            .map(|part| part.as_os_str().to_string_lossy().to_lowercase()))
}
fn root(record: &Record) -> Option<PathBuf> {
    record.entry.location.as_deref().and_then(local_path)
}
pub(super) fn safe_root(record: &Record) -> Result<PathBuf, Error> {
    let root =
        root(record).ok_or_else(|| super::invalid("Каталог установки отсутствует в источнике."))?;
    if !windows_sources::fixed_drive(&root) {
        return Err(error(
            "app_remote_path",
            Category::Unsupported,
            "Каталог должен находиться на локальном фиксированном диске.",
        ));
    }
    crate::cleanup_fs::pin_directories(&root, true).map_err(|e| Error::io("apps", &e))?;
    Ok(root)
}
pub(super) fn is_broad(path: &Path) -> bool {
    [
        "SystemRoot",
        "ProgramFiles",
        "ProgramFiles(x86)",
        "ProgramData",
        "USERPROFILE",
        "APPDATA",
        "LOCALAPPDATA",
        "PUBLIC",
    ]
    .into_iter()
    .filter_map(std::env::var_os)
    .any(|folder| same(path, Path::new(&folder)))
        || path.file_name().is_some_and(|n| {
            matches!(
                n.to_string_lossy().to_lowercase().as_str(),
                "users"
                    | "windowsapps"
                    | "windows"
                    | "program files"
                    | "program files (x86)"
                    | "programdata"
                    | "appdata"
            )
        })
}
pub(super) fn scan_root<'a>(
    record: &Record,
    others: impl Iterator<Item = &'a Record>,
) -> Result<(PathBuf, bool), Error> {
    let path = safe_root(record)?;
    if is_broad(&path) {
        return Err(super::invalid(
            "Регистрация указывает на общий системный каталог.",
        ));
    }
    let shared = others
        .filter(|other| other.entry.id != record.entry.id)
        .filter_map(root)
        .any(|other| same(&path, &other) || under(&path, &other) || under(&other, &path));
    Ok((path, shared))
}
pub(super) fn exe(record: &Record) -> Option<PathBuf> {
    if let Some(exe) = &record.executable
        && root(record).is_some_and(|root| under(exe, &root) && !is_broad(&root))
    {
        return Some(exe.clone());
    }
    if record.package_name.is_some() {
        let path = safe_root(record).ok()?;
        return windows_sources::manifest_exe(&path);
    }
    None
}

#[derive(Serialize)]
pub(super) struct Signal {
    pub(super) source: String,
    pub(super) target: Option<String>,
    pub(super) state: &'static str,
    pub(super) basis: &'static str,
}
pub(in crate::app_manager) fn path_state(path: &Path, directory: bool) -> &'static str {
    if !windows_sources::fixed_drive(path) {
        return "unavailable";
    }
    if directory {
        return match crate::cleanup_fs::pin_directories(path, true) {
            Ok(_) => "present",
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => "missing",
            _ => "unavailable",
        };
    }
    match crate::cleanup_fs::open_storage_metadata(path, false) {
        Ok(file)
            if file
                .metadata()
                .is_ok_and(|m| m.is_file() && !crate::metadata_is_reparse(&m)) =>
        {
            "present"
        }
        Ok(_) => "unavailable",
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => "missing",
        _ => "unavailable",
    }
}
pub(super) fn signals(record: &Record) -> Vec<Signal> {
    let candidate = root(record);
    let base = Signal {
        source: record.entry.source.clone(),
        target: record.entry.location.clone(),
        state: candidate
            .as_deref()
            .map(|p| path_state(p, true))
            .unwrap_or("unknown"),
        basis: "Зарегистрированный каталог установки",
    };
    let mut result = vec![base];
    if let Some(path) = &record.executable {
        result.push(Signal {
            source: record.entry.source.clone(),
            target: Some(path.to_string_lossy().into_owned()),
            state: path_state(path, false),
            basis: "Цель DisplayIcon. Возможно, изменился только файл значка.",
        });
    }
    result
}

#[derive(Serialize)]
pub(crate) struct Process {
    pid: u32,
    start_time: u64,
    name: String,
    cpu_usage: Option<f32>,
    memory_mb: f64,
    creation_filetime: Option<String>,
    confirmed_target: Option<crate::process_intelligence::Identity>,
    evidence: &'static str,
}
#[derive(Serialize)]
pub(crate) struct Startup {
    id: String,
    name: String,
    pub(super) location: String,
    enabled: bool,
    pub(super) target_status: &'static str,
    #[serde(skip)]
    pub(super) target_path: Option<String>,
    pub(super) evidence: &'static str,
}

pub(super) fn processes(record: &Record, items: Vec<ProcessItem>) -> Vec<Process> {
    let root = root(record).filter(|p| !is_broad(p));
    let main = record.executable.as_deref();
    items
        .into_iter()
        .filter_map(|item| {
            let identity = crate::process_intelligence::Identity::from_item(&item);
            let mut association = None;
            let evidence = if let Some(full) = &record.package_name {
                let found = windows_sources::package_process(item.pid, identity)?;
                association = identity.filter(|_| found.eq_ignore_ascii_case(full));
                found
                    .eq_ignore_ascii_case(full)
                    .then_some("Windows PackageFullName")?
            } else {
                let path = local_path(&item.exe_path)?;
                if main.is_some_and(|e| same(e, &path)) {
                    association = identity.filter(|&id| process_image_matches(id, &path));
                    "Точный путь из DisplayIcon"
                } else if root.as_deref().is_some_and(|r| under(&path, r)) {
                    "Путь внутри каталога установки · возможная связь"
                } else {
                    return None;
                }
            };
            Some(Process {
                pid: item.pid,
                start_time: item.start_time,
                name: item.name,
                cpu_usage: item.cpu_usage,
                memory_mb: item.memory_mb,
                creation_filetime: item.creation_filetime,
                confirmed_target: association,
                evidence,
            })
        })
        .take(256)
        .collect()
}
fn process_image_matches(id: crate::process_intelligence::Identity, path: &Path) -> bool {
    use crate::win_process_ffi::{
        OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, ScopedHandle, filetime_ticks,
        query_handle_creation, query_handle_image_path,
    };
    let handle = ScopedHandle(unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, id.pid) });
    if handle.0.is_null()
        || !query_handle_creation(handle.0)
            .is_ok_and(|time| filetime_ticks(time) == id.creation_filetime)
    {
        return false;
    }
    query_handle_image_path(handle.0)
        .and_then(|image| local_path(&image))
        .is_some_and(|image| same(path, &image))
}

pub(super) fn startup(record: &Record, items: &[StartupItem]) -> Vec<Startup> {
    let root = root(record).filter(|p| !is_broad(p));
    let main = record.executable.as_deref();
    let mut seen = HashSet::new();
    items
        .iter()
        .filter_map(|item| {
            let family = item
                .id
                .strip_prefix("msix|")
                .and_then(|x| x.split_once('|'))
                .map(|(family, _)| family);
            let path = local_path(&item.clean_path);
            let evidence = if family
                .zip(record.family.as_deref())
                .is_some_and(|(a, b)| a.eq_ignore_ascii_case(b))
            {
                "Семейство пакета и задача автозагрузки"
            } else if let Some(path) = &path {
                if main.is_some_and(|e| same(e, path)) {
                    "Точный путь из DisplayIcon"
                } else if root.as_deref().is_some_and(|r| under(path, r)) {
                    "Путь внутри каталога установки · возможная связь"
                } else {
                    return None;
                }
            } else {
                return None;
            };
            if !seen.insert(&item.id) {
                return None;
            }
            let target_status = path
                .as_deref()
                .map(|p| path_state(p, false))
                .unwrap_or("unknown");
            Some(Startup {
                id: item.id.clone(),
                name: item.name.clone(),
                location: item.location.clone(),
                enabled: item.enabled,
                target_status,
                target_path: path.map(|p| p.to_string_lossy().into_owned()),
                evidence,
            })
        })
        .take(128)
        .collect()
}

pub(super) fn icon(record: &Record) -> Option<String> {
    use base64::{Engine, engine::general_purpose::STANDARD};
    use std::io::{BufReader, Cursor, Read};
    if let Some(path) = &record.logo {
        let root = root(record)?;
        let candidates = std::iter::once(path.clone()).chain(
            [100, 125, 150, 200, 400].iter().filter_map(|scale| {
                let stem = path.file_stem()?.to_str()?;
                let extension = path.extension()?.to_str()?;
                Some(path.with_file_name(format!("{stem}.scale-{scale}.{extension}")))
            }),
        );
        for candidate in candidates {
            if !under(&candidate, &root)
                || !candidate
                    .extension()
                    .is_some_and(|x| x.eq_ignore_ascii_case("png"))
            {
                continue;
            }
            let Ok(file) = safe_file(&candidate) else {
                continue;
            };
            let mut bytes = Vec::new();
            if file.take(1024 * 1024 + 1).read_to_end(&mut bytes).is_err()
                || bytes.len() > 1024 * 1024
            {
                continue;
            }
            let mut reader = image::ImageReader::with_format(
                BufReader::new(Cursor::new(bytes)),
                image::ImageFormat::Png,
            );
            let mut limits = image::Limits::default();
            limits.max_image_width = Some(1024);
            limits.max_image_height = Some(1024);
            limits.max_alloc = Some(8 * 1024 * 1024);
            reader.limits(limits);
            let Ok(image) = reader.decode() else {
                continue;
            };
            let mut png = Cursor::new(Vec::new());
            image
                .thumbnail(32, 32)
                .write_to(&mut png, image::ImageFormat::Png)
                .ok()?;
            return Some(STANDARD.encode(png.into_inner()));
        }
    }
    let exe = record.executable.as_deref()?;
    let _pin = crate::cleanup_fs::pin_directories(exe.parent()?, true).ok()?;
    let _file = safe_file(exe).ok()?;
    crate::extract_exe_icon_png_base64(exe.to_str()?)
}
