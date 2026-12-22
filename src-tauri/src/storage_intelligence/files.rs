use crate::{
    aurora_core::{
        contracts::{Category, Error},
        operations::Ticket,
    },
    storage_index::{IndexedStamp, StorageIndex},
};
use serde::Serialize;
use std::{
    fs::File,
    io::{self, Read},
    path::{Path, PathBuf},
    time::UNIX_EPOCH,
};

pub(super) const SOURCE: &str = "storage";
pub(super) const INDEX_SCOPE: &str = "Результат относится к файлу, открытому во время операции. При сканировании сохраняются размер и время изменения, если оно доступно. Идентичность записи на момент сканирования не подтверждается.";

pub(super) fn write_index_scope(out: &mut impl io::Write) -> Result<(), Error> {
    crate::aurora_core::reports::write_csv_record(out, &["Границы проверки", INDEX_SCOPE])
}

pub(super) const CHUNK: usize = 256 * 1024;

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(super) struct Identity {
    volume: u64,
    file: [u8; 16],
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(super) struct Stamp {
    pub identity: Identity,
    pub size: u64,
    pub links: u32,
    pub modified: Option<u64>,
    changed: i64,
}

#[derive(Clone, Serialize)]
pub(crate) struct FileRow {
    pub id: String,
    pub path: String,
    pub name: String,
    pub size: u64,
    pub modified: Option<u64>,
}

pub(super) fn resolve(index: &StorageIndex, id: &str) -> Result<(PathBuf, IndexedStamp), Error> {
    if id.len() > 16384 {
        return Err(Error::invalid(
            SOURCE,
            "Слишком длинный идентификатор файла.",
        ));
    }
    index.file_stamp(id).ok_or_else(|| {
        Error::new(
            "file_not_indexed",
            Category::NotFound,
            SOURCE,
            "Файл отсутствует в снимке.",
        )
    })
}

pub(super) fn row(path: &Path, id: &str, stamp: Stamp) -> FileRow {
    FileRow {
        id: id.into(),
        path: path.to_string_lossy().into_owned(),
        name: path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned(),
        size: stamp.size,
        modified: stamp.modified,
    }
}

pub(super) fn cancelled(ticket: &Ticket) -> Result<(), Error> {
    if ticket.cancelled() {
        Err(Error::cancelled(SOURCE))
    } else {
        Ok(())
    }
}

pub(super) fn changed() -> Error {
    Error::new(
        "file_changed",
        Category::Conflict,
        SOURCE,
        "Файл изменился. Обновите снимок или повторите операцию.",
    )
}

pub(super) fn file_error(err: &io::Error) -> Error {
    if err.kind() == io::ErrorKind::InvalidData {
        Error::new(
            "unsafe_file",
            Category::Unsupported,
            SOURCE,
            "Ссылка, облачная заглушка или неподдерживаемый путь пропущены.",
        )
    } else {
        Error::io(SOURCE, err)
    }
}

pub(super) fn open(
    path: &Path,
    expected: IndexedStamp,
    previous: Option<Stamp>,
) -> Result<(File, Stamp), Error> {
    let file = crate::cleanup_fs::open_indexed_storage_file(path).map_err(|e| file_error(&e))?;
    let current = stamp(&file)?;
    require_observed_stamp(expected, previous, current)?;
    Ok((file, current))
}

fn require_observed_stamp(
    expected: IndexedStamp,
    previous: Option<Stamp>,
    current: Stamp,
) -> Result<(), Error> {
    if expected.bytes != current.size
        || expected
            .modified_ms
            .is_some_and(|time| current.modified != Some(time))
        || previous.is_some_and(|old| old != current)
    {
        return Err(changed());
    }
    Ok(())
}

#[test]
fn index_metadata_match_and_physical_identity_have_distinct_guarantees() {
    let index = IndexedStamp {
        bytes: 14,
        modified_ms: Some(50),
    };
    let first = Stamp {
        identity: Identity {
            volume: 1,
            file: [1; 16],
        },
        size: 14,
        links: 1,
        modified: Some(50),
        changed: 45,
    };
    let other = Stamp {
        identity: Identity {
            volume: 1,
            file: [2; 16],
        },
        ..first
    };
    assert!(require_observed_stamp(index, None, other).is_ok());
    assert_eq!(
        require_observed_stamp(index, Some(first), other)
            .unwrap_err()
            .code,
        "file_changed"
    );
    assert!(require_observed_stamp(index, Some(first), first).is_ok());
    let mut csv = Vec::new();
    write_index_scope(&mut csv).unwrap();
    assert!(String::from_utf8(csv).unwrap().contains(INDEX_SCOPE));
}

pub(super) fn verify(file: &File, previous: Stamp) -> Result<(), Error> {
    if stamp(file)? != previous {
        Err(changed())
    } else {
        Ok(())
    }
}

pub(super) fn stamp(file: &File) -> Result<Stamp, Error> {
    let meta = file.metadata().map_err(|e| file_error(&e))?;
    let (identity, changed, links) = physical_identity(file).map_err(|e| file_error(&e))?;
    Ok(Stamp {
        identity,
        size: meta.len(),
        links,
        modified: meta
            .modified()
            .ok()
            .and_then(|value| value.duration_since(UNIX_EPOCH).ok())
            .map(|value| value.as_millis() as u64),
        changed,
    })
}

#[cfg(windows)]
fn physical_identity(file: &File) -> io::Result<(Identity, i64, u32)> {
    use std::os::windows::io::AsRawHandle;
    use windows::Win32::{
        Foundation::HANDLE,
        Storage::FileSystem::{
            FILE_BASIC_INFO, FILE_ID_INFO, FILE_STANDARD_INFO, FileBasicInfo, FileIdInfo,
            FileStandardInfo, GetFileInformationByHandleEx,
        },
    };
    let handle = HANDLE(file.as_raw_handle());
    let mut index = FILE_ID_INFO::default();
    let mut basic = FILE_BASIC_INFO::default();
    let mut standard = FILE_STANDARD_INFO::default();
    // Both output buffers match the selected information class and outlive the calls.
    unsafe {
        GetFileInformationByHandleEx(
            handle,
            FileIdInfo,
            (&mut index as *mut FILE_ID_INFO).cast(),
            size_of::<FILE_ID_INFO>() as u32,
        )
        .map_err(|error| io::Error::from_raw_os_error(error.code().0 & 0xffff))?;
        GetFileInformationByHandleEx(
            handle,
            FileBasicInfo,
            (&mut basic as *mut FILE_BASIC_INFO).cast(),
            size_of::<FILE_BASIC_INFO>() as u32,
        )
        .map_err(|error| io::Error::from_raw_os_error(error.code().0 & 0xffff))?;
        GetFileInformationByHandleEx(
            handle,
            FileStandardInfo,
            (&mut standard as *mut FILE_STANDARD_INFO).cast(),
            size_of::<FILE_STANDARD_INFO>() as u32,
        )
        .map_err(|error| io::Error::from_raw_os_error(error.code().0 & 0xffff))?;
    }
    Ok((
        Identity {
            volume: index.VolumeSerialNumber,
            file: index.FileId.Identifier,
        },
        basic.ChangeTime,
        standard.NumberOfLinks,
    ))
}

#[cfg(not(windows))]
fn physical_identity(_: &File) -> io::Result<(Identity, i64, u32)> {
    Err(io::ErrorKind::Unsupported.into())
}

pub(super) fn read(file: &mut File, buffer: &mut [u8], bytes: &mut u64) -> Result<usize, Error> {
    loop {
        match file.read(buffer) {
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            Err(err) => return Err(file_error(&err)),
            Ok(count) => {
                *bytes = bytes.saturating_add(count as u64);
                return Ok(count);
            }
        }
    }
}

#[derive(Default, Clone, Serialize)]
pub(crate) struct Skips {
    pub missing: u64,
    pub access: u64,
    pub busy: u64,
    pub unsafe_path: u64,
    pub changed: u64,
    pub other: u64,
}
impl Skips {
    pub fn record(&mut self, err: Error) -> Result<(), Error> {
        match err.category {
            Category::Cancelled => return Err(err),
            Category::NotFound => self.missing += 1,
            Category::AccessDenied => self.access += 1,
            Category::ResourceBusy => self.busy += 1,
            Category::Unsupported => self.unsafe_path += 1,
            Category::Conflict => self.changed += 1,
            _ => self.other += 1,
        }
        Ok(())
    }
    pub fn total(&self) -> u64 {
        self.missing + self.access + self.busy + self.unsafe_path + self.changed + self.other
    }
}
