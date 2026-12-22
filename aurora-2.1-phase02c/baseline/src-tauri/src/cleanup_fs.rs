use std::fs::{self, File, Metadata, OpenOptions};
use std::io;
use std::path::{Component, Path, PathBuf, Prefix};
use std::time::{Duration, SystemTime};

#[cfg(windows)]
use std::os::windows::fs::OpenOptionsExt;

#[derive(Clone, Debug, Default, serde::Deserialize, serde::Serialize)]
pub(crate) struct Skipped {
    pub(crate) access: u64,
    pub(crate) busy: u64,
    pub(crate) protected: u64,
    pub(crate) error: u64,
}

impl Skipped {
    pub(crate) fn total(&self) -> u64 {
        self.access + self.busy + self.protected + self.error
    }

    fn record(&mut self, error: io::Error) {
        match error.raw_os_error() {
            Some(2 | 3) => {}
            Some(5 | 1314) => self.access += 1,
            Some(32 | 33) => self.busy += 1,
            _ if error.kind() == io::ErrorKind::NotFound => {}
            _ if error.kind() == io::ErrorKind::InvalidData => self.protected += 1,
            _ => self.error += 1,
        }
    }
}

#[derive(Default)]
pub(crate) struct ResultCounts {
    pub(crate) files: u64,
    pub(crate) bytes: u64,
    pub(crate) skipped: Skipped,
}

fn protected() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "Protected cleanup path")
}

#[cfg(windows)]
fn open_for_inspection(path: &Path, delete: bool) -> io::Result<File> {
    open_entry(path, delete, 0)
}

#[cfg(windows)]
fn open_entry(path: &Path, delete: bool, flags: u32) -> io::Result<File> {
    // Open the entry itself and keep it pinned against modification/rename while in use.
    const READ_ATTRIBUTES: u32 = 0x80;
    const DELETE: u32 = 0x1_0000;
    const SHARE_READ: u32 = 1;
    const BACKUP_SEMANTICS: u32 = 0x0200_0000;
    const OPEN_REPARSE_POINT: u32 = 0x0020_0000;
    OpenOptions::new()
        .access_mode(if delete {
            READ_ATTRIBUTES | DELETE
        } else {
            READ_ATTRIBUTES
        })
        .share_mode(SHARE_READ)
        .custom_flags(BACKUP_SEMANTICS | OPEN_REPARSE_POINT | flags)
        .open(path)
}

#[cfg(windows)]
fn open_clean_directory(path: &Path) -> io::Result<File> {
    open_clean_directory_with_flags(path, 0)
}

#[cfg(windows)]
fn open_clean_directory_with_flags(path: &Path, flags: u32) -> io::Result<File> {
    let handle = open_entry(path, false, flags)?;
    let meta = handle.metadata()?;
    if !meta.is_dir() || crate::metadata_is_reparse(&meta) {
        return Err(protected());
    }
    Ok(handle)
}

#[cfg(windows)]
fn final_path(file: &File) -> io::Result<PathBuf> {
    use std::ffi::OsString;
    use std::os::windows::{ffi::OsStringExt, io::AsRawHandle};
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::Storage::FileSystem::{FILE_NAME_NORMALIZED, GetFinalPathNameByHandleW};

    let handle = HANDLE(file.as_raw_handle());
    let mut buffer = vec![0; 260];
    loop {
        let length = unsafe { GetFinalPathNameByHandleW(handle, &mut buffer, FILE_NAME_NORMALIZED) }
            as usize;
        if length == 0 {
            return Err(io::Error::last_os_error());
        }
        if length < buffer.len() {
            return Ok(PathBuf::from(OsString::from_wide(&buffer[..length])));
        }
        buffer.resize(length + 1, 0);
    }
}

#[cfg(windows)]
fn require_final_parent(entry_path: &Path, parent_path: &Path) -> io::Result<()> {
    if !entry_path.parent().is_some_and(|actual| {
        actual
            .as_os_str()
            .eq_ignore_ascii_case(parent_path.as_os_str())
    }) {
        return Err(protected());
    }
    Ok(())
}

#[cfg(windows)]
pub(crate) fn pin_root(path: &Path) -> io::Result<Vec<File>> {
    pin_directories(path, false)
}

#[cfg(windows)]
fn pin_directories(path: &Path, allow_volume_root: bool) -> io::Result<Vec<File>> {
    let mut components = path.components();
    let Some(Component::Prefix(prefix)) = components.next() else {
        return Err(protected());
    };
    if !matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_))
        || components.next() != Some(Component::RootDir)
    {
        return Err(protected());
    }
    let mut current = PathBuf::from(prefix.as_os_str());
    current.push(r"\");
    if allow_volume_root {
        use std::os::windows::ffi::OsStrExt;
        use windows::{Win32::Storage::FileSystem::GetDriveTypeW, core::PCWSTR};
        let wide: Vec<u16> = current.as_os_str().encode_wide().chain([0]).collect();
        // DRIVE_REMOVABLE, DRIVE_FIXED, DRIVE_CDROM and DRIVE_RAMDISK.
        if !matches!(
            unsafe { GetDriveTypeW(PCWSTR(wide.as_ptr())) },
            2 | 3 | 5 | 6
        ) {
            return Err(protected());
        }
    }
    let flags = if allow_volume_root { OPEN_NO_RECALL } else { 0 };
    let drive = open_clean_directory_with_flags(&current, flags)?;
    let mut parent = final_path(&drive)?;
    let mut handles = vec![drive];
    for component in components {
        let Component::Normal(name) = component else {
            return Err(protected());
        };
        current.push(name);
        let directory = open_clean_directory_with_flags(&current, flags)?;
        let resolved = final_path(&directory)?;
        require_final_parent(&resolved, &parent)?;
        parent = resolved;
        handles.push(directory);
    }
    if !allow_volume_root && handles.len() <= 1 {
        return Err(protected());
    }
    Ok(handles)
}

#[cfg(windows)]
const OPEN_NO_RECALL: u32 = 0x0010_0000;

#[cfg(windows)]
pub(crate) fn open_indexed_storage_file(path: &Path) -> io::Result<File> {
    use std::os::windows::fs::MetadataExt;
    const OPEN_REPARSE_POINT: u32 = 0x0020_0000;
    const UNSAFE_ATTRIBUTES: u32 = 0x400 | 0x1000 | 0x40000 | 0x400000;

    let parent = path.parent().ok_or_else(protected)?;
    let chain = pin_directories(parent, true)?;
    let resolved_parent = final_path(chain.last().ok_or_else(protected)?)?;
    let inspected = open_entry(path, false, OPEN_NO_RECALL)?;
    let verify = |file: &File| {
        let meta = file.metadata()?;
        if !meta.is_file() || meta.file_attributes() & UNSAFE_ATTRIBUTES != 0 {
            return Err(protected());
        }
        require_final_parent(&final_path(file)?, &resolved_parent)
    };
    verify(&inspected)?;
    let file = OpenOptions::new()
        .read(true)
        .share_mode(1)
        .custom_flags(OPEN_REPARSE_POINT | OPEN_NO_RECALL)
        .open(path)?;
    verify(&file)?;
    Ok(file)
}

#[cfg(not(windows))]
pub(crate) fn open_indexed_storage_file(_: &Path) -> io::Result<File> {
    Err(io::ErrorKind::Unsupported.into())
}

#[cfg(windows)]
fn delete_open_file(file: &File) -> io::Result<()> {
    use std::os::windows::io::AsRawHandle;
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, FILE_DISPOSITION_INFO, FileDispositionInfo,
        GetFileInformationByHandle, SetFileInformationByHandle,
    };

    let handle = HANDLE(file.as_raw_handle());
    let mut identity = BY_HANDLE_FILE_INFORMATION::default();
    unsafe { GetFileInformationByHandle(handle, &mut identity) }
        .map_err(|_| io::Error::last_os_error())?;
    if identity.nNumberOfLinks != 1 {
        return Err(protected());
    }
    let disposition = FILE_DISPOSITION_INFO { DeleteFile: true };
    unsafe {
        SetFileInformationByHandle(
            handle,
            FileDispositionInfo,
            (&disposition as *const FILE_DISPOSITION_INFO).cast(),
            size_of::<FILE_DISPOSITION_INFO>() as u32,
        )
    }
    .map_err(|_| io::Error::last_os_error())
}

#[cfg(windows)]
pub(crate) fn delete_verified_file(path: &Path, pinned_parent: &File) -> io::Result<()> {
    let file = open_for_inspection(path, true)?;
    let meta = file.metadata()?;
    if !meta.is_file() || crate::metadata_is_reparse(&meta) || meta.permissions().readonly() {
        return Err(protected());
    }
    require_final_parent(&final_path(&file)?, &final_path(pinned_parent)?)?;
    delete_open_file(&file)
}

fn old_enough(meta: &Metadata, now: SystemTime, age: Duration) -> bool {
    age.is_zero()
        || meta.modified().is_ok_and(|modified| {
            now.duration_since(modified)
                .is_ok_and(|elapsed| elapsed >= age)
        })
}

#[cfg(windows)]
pub(crate) fn visit(
    root: &Path,
    delete: bool,
    recursive: bool,
    age: Duration,
    filter: impl Fn(&Path, bool) -> bool,
    result: &mut ResultCounts,
    cancel: Option<&std::sync::atomic::AtomicBool>,
) {
    let chain = match pin_root(root) {
        Ok(chain) => chain,
        Err(error) => {
            result.skipped.record(error);
            return;
        }
    };
    let Some(pinned_root) = chain.last() else {
        return;
    };
    match final_path(pinned_root) {
        Ok(parent) => walk(
            root,
            &parent,
            delete,
            recursive,
            age,
            SystemTime::now(),
            &filter,
            result,
            cancel,
        ),
        Err(error) => result.skipped.record(error),
    }
}

#[cfg(windows)]
fn walk(
    path: &Path,
    parent: &Path,
    delete: bool,
    recursive: bool,
    age: Duration,
    now: SystemTime,
    filter: &impl Fn(&Path, bool) -> bool,
    result: &mut ResultCounts,
    cancel: Option<&std::sync::atomic::AtomicBool>,
) {
    let entries = match fs::read_dir(path) {
        Ok(entries) => entries,
        Err(error) => {
            result.skipped.record(error);
            return;
        }
    };
    for entry in entries {
        if cancel.is_some_and(|token| token.load(std::sync::atomic::Ordering::Relaxed)) {
            return;
        }
        let entry = match entry {
            Ok(entry) => entry,
            Err(error) => {
                result.skipped.record(error);
                continue;
            }
        };
        let path = entry.path();
        let inspected = (|| -> io::Result<Option<u64>> {
            let initial = entry.metadata()?;
            if crate::metadata_is_reparse(&initial) || !filter(&path, initial.is_dir()) {
                return Err(protected());
            }
            if initial.is_dir() {
                if recursive {
                    let pinned_directory = open_clean_directory(&path)?;
                    let resolved = final_path(&pinned_directory)?;
                    require_final_parent(&resolved, parent)?;
                    walk(
                        &path, &resolved, delete, recursive, age, now, filter, result, cancel,
                    );
                }
                return Ok(None);
            }
            let file = open_for_inspection(&path, delete)?;
            let meta = file.metadata()?;
            if !meta.is_file()
                || crate::metadata_is_reparse(&meta)
                || !old_enough(&meta, now, age)
                || (delete && meta.permissions().readonly())
            {
                return Err(protected());
            }
            if delete {
                require_final_parent(&final_path(&file)?, parent)?;
                delete_open_file(&file)?;
            }
            Ok(Some(meta.len()))
        })();
        match inspected {
            Ok(Some(size)) => {
                result.files += 1;
                result.bytes = result.bytes.saturating_add(size);
            }
            Ok(None) => {}
            Err(error) => result.skipped.record(error),
        }
    }
}

#[cfg(not(windows))]
pub(crate) fn visit(
    _root: &Path,
    _delete: bool,
    _recursive: bool,
    _age: Duration,
    _filter: impl Fn(&Path, bool) -> bool,
    result: &mut ResultCounts,
    _cancel: Option<&std::sync::atomic::AtomicBool>,
) {
    result.skipped.error += 1;
}

#[test]
#[cfg(windows)]
fn skips_junctions_at_the_root_and_inside_cleanup() {
    let fixture = tempfile::tempdir().unwrap();
    let outside = fixture.path().join("outside");
    let target = fixture.path().join("allowed");
    fs::create_dir(&outside).unwrap();
    fs::create_dir(&target).unwrap();
    let sentinel = outside.join("keep");
    fs::write(&sentinel, "unchanged").unwrap();
    let link = target.join("link");
    let status = crate::windows_host::system_command("cmd")
        .args(["/d", "/c", "mklink", "/J"])
        .arg(&link)
        .arg(&outside)
        .stdout(std::process::Stdio::null())
        .status()
        .unwrap();
    assert!(status.success());
    for root in [&link, &target] {
        let mut counts = ResultCounts::default();
        visit(
            root,
            true,
            true,
            Duration::ZERO,
            |_, _| true,
            &mut counts,
            None,
        );
        assert_eq!(counts.files, 0);
        assert_eq!(counts.skipped.protected, 1);
        assert_eq!(fs::read_to_string(&sentinel).unwrap(), "unchanged");
    }
    fs::remove_dir(link).unwrap();
}

#[test]
#[cfg(windows)]
fn protects_fresh_and_busy_files_and_deletes_an_eligible_file() {
    let fixture = tempfile::tempdir().unwrap();
    let fresh = fixture.path().join("fresh");
    let old = fixture.path().join("old");
    let busy = fixture.path().join("busy");
    for path in [&fresh, &old, &busy] {
        fs::write(path, b"cleanup fixture").unwrap();
    }
    for path in [&old, &busy] {
        File::options()
            .write(true)
            .open(path)
            .unwrap()
            .set_modified(SystemTime::now() - Duration::from_secs(48 * 3600))
            .unwrap();
    }
    let _busy_handle = File::options()
        .read(true)
        .share_mode(0)
        .open(&busy)
        .unwrap();
    let mut counts = ResultCounts::default();
    visit(
        fixture.path(),
        true,
        true,
        Duration::from_secs(24 * 3600),
        |_, _| true,
        &mut counts,
        None,
    );
    assert_eq!(counts.files, 1);
    assert_eq!(counts.skipped.busy, 1);
    assert_eq!(counts.skipped.protected, 1);
    assert!(!old.exists());
    assert!(fresh.exists());
    assert!(busy.exists());
}
