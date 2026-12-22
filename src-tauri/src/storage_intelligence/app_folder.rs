use super::{
    file_details,
    files::{self, Identity},
    hashing,
};
use crate::{
    aurora_core::{
        contracts::{Category, Error},
        operations::Ticket,
    },
    cleanup_fs,
};
use serde::Serialize;
use std::{
    collections::HashSet,
    fs,
    path::Path,
    time::{Duration, Instant},
};

#[derive(Default, Serialize)]
pub(crate) struct Footprint {
    pub logical: u64,
    pub allocated: Option<u64>,
    pub allocated_files: u64,
    pub files: u64,
    pub directories: u64,
    pub shared_files: u64,
    pub skipped_links: u64,
    pub skipped: u64,
    pub bounded: bool,
    pub elapsed_ms: u64,
}
impl Footprint {
    pub fn partial(&self) -> bool {
        self.skipped != 0
            || self.skipped_links != 0
            || self.bounded
            || self.allocated_files + self.shared_files < self.files
    }
}

#[cfg(windows)]
fn allocation(path: &Path, expected: &fs::Metadata) -> Option<(Identity, u64, u32, u64)> {
    use std::os::windows::{fs::MetadataExt, io::AsRawHandle};
    use windows::Win32::{
        Foundation::HANDLE,
        Storage::FileSystem::{FILE_STANDARD_INFO, FileStandardInfo},
    };
    let file = cleanup_fs::open_storage_metadata(path, false).ok()?;
    let meta = file.metadata().ok()?;
    if !meta.is_file() || meta.file_attributes() & (0x400 | 0x1000 | 0x40000 | 0x400000) != 0 {
        return None;
    }
    if meta.len() != expected.len() || meta.last_write_time() != expected.last_write_time() {
        return None;
    }
    let stamp = files::stamp(&file).ok()?;
    let info: FILE_STANDARD_INFO =
        file_details::query(HANDLE(file.as_raw_handle()), FileStandardInfo)?;
    Some((
        stamp.identity,
        u64::try_from(info.AllocationSize).ok()?,
        stamp.links,
        stamp.size,
    ))
}

#[cfg(not(windows))]
fn allocation(_: &Path, _: &fs::Metadata) -> Option<(Identity, u64, u32, u64)> {
    None
}

pub(crate) fn measure(path: &Path, ticket: &Ticket) -> Result<Footprint, Error> {
    #[cfg(windows)]
    let _root = cleanup_fs::pin_directories(path, true).map_err(|e| files::file_error(&e))?;
    const MAX_ENTRIES: usize = 100_000;
    let started = Instant::now();
    let timeout = Duration::from_secs(24);
    let mut result = Footprint {
        allocated: Some(0),
        ..Footprint::default()
    };
    let mut seen = HashSet::new();
    let mut queue = vec![(path.to_path_buf(), 0u8)];
    let mut inspected = 0;
    'scan: while let Some((folder, depth)) = queue.pop() {
        files::cancelled(ticket)?;
        #[cfg(windows)]
        let Ok(_parents) = cleanup_fs::pin_directories(&folder, true) else {
            result.skipped += 1;
            continue;
        };
        let Ok(entries) = fs::read_dir(&folder) else {
            if depth == 0 {
                return Err(Error::new(
                    "app_folder_unreadable",
                    Category::AccessDenied,
                    "apps",
                    "Каталог установки недоступен для чтения.",
                ));
            }
            result.skipped += 1;
            continue;
        };
        if depth != 0 {
            result.directories += 1;
        }
        for item in entries {
            files::cancelled(ticket)?;
            if inspected >= MAX_ENTRIES || started.elapsed() >= timeout {
                result.bounded = true;
                break 'scan;
            }
            inspected += 1;
            if inspected % 256 == 0 {
                ticket.progress("Измерение каталога установки", None);
            }
            let Ok(item) = item else {
                result.skipped += 1;
                continue;
            };
            let Ok(meta) = fs::symlink_metadata(item.path()) else {
                result.skipped += 1;
                continue;
            };
            #[cfg(windows)]
            {
                use std::os::windows::fs::MetadataExt;
                if meta.file_attributes() & (0x400 | 0x1000 | 0x40000 | 0x400000) != 0 {
                    result.skipped_links += 1;
                    continue;
                }
            }
            if meta.file_type().is_symlink() {
                result.skipped_links += 1;
            } else if meta.is_dir() {
                if depth < 48 {
                    queue.push((item.path(), depth + 1));
                } else {
                    result.skipped += 1;
                }
            } else if meta.is_file() {
                result.files += 1;
                match allocation(&item.path(), &meta) {
                    Some((identity, allocated, links, bytes)) if meta.len() == bytes => {
                        result.logical += bytes;
                        result.shared_files += u64::from(links > 1);
                        if seen.insert(identity) {
                            *result.allocated.get_or_insert_default() += allocated;
                            result.allocated_files += 1;
                        }
                    }
                    _ => {
                        result.logical += meta.len();
                        result.skipped += 1;
                    }
                }
            }
        }
    }
    if result.allocated_files == 0
        && (result.skipped > 0 || result.skipped_links > 0 || result.bounded)
    {
        result.allocated = None;
    }
    result.elapsed_ms = started.elapsed().as_millis() as u64;
    Ok(result)
}

pub(crate) fn executable(path: &Path) -> Result<file_details::Details, Error> {
    file_details::inspect(path, None, file_details::Section::Executable)
}

pub(crate) fn hash(path: &Path, ticket: &Ticket) -> Result<String, Error> {
    let mut handle =
        cleanup_fs::open_indexed_storage_file(path).map_err(|e| files::file_error(&e))?;
    let stamp = files::stamp(&handle)?;
    if stamp.size > 4 * 1024 * 1024 * 1024 {
        return Err(Error::new(
            "app_hash_size",
            Category::Unsupported,
            "apps",
            "SHA-256 через Inspector ограничен файлами до 4 ГиБ.",
        ));
    }
    let mut bytes = 0;
    let deadline = Instant::now() + Duration::from_secs(60);
    let digest = hashing::stream_with_deadline(
        &mut handle,
        stamp,
        &mut bytes,
        ticket,
        Some(deadline),
        |done| {
            if let Some(percent) = done.saturating_mul(100).checked_div(stamp.size) {
                ticket.progress("Чтение SHA-256", Some(percent as u8));
            }
        },
    )?;
    Ok(hashing::hex(&digest))
}
