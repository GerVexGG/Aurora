use super::{
    file_security,
    files::{self, SOURCE},
    pe_metadata,
};
use crate::aurora_core::{
    contracts::{Category, Error},
    reports::write_csv_record as csv,
};
use serde::{Deserialize, Serialize};
use std::{
    fs::File,
    io::Read,
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Section {
    Overview,
    Security,
    Executable,
}

#[derive(Serialize)]
#[serde(tag = "section", content = "value", rename_all = "snake_case")]
pub(crate) enum Details {
    Overview(Overview),
    Security(file_security::Security),
    Executable(pe_metadata::Executable),
}

#[derive(Serialize)]
pub(crate) struct Overview {
    name: String,
    path: String,
    extension: Option<String>,
    kind: String,
    logical_size: u64,
    allocated: Option<u64>,
    created: Option<u64>,
    modified: Option<u64>,
    accessed: Option<u64>,
    attributes: Vec<&'static str>,
    link_count: Option<u32>,
    file_id: Option<String>,
    volume_id: Option<String>,
    reparse_tag: Option<String>,
    cloud: Option<&'static str>,
}
fn matches_index(meta: &std::fs::Metadata, indexed: crate::storage_index::IndexedStamp) -> bool {
    indexed.bytes == meta.len()
        && indexed
            .modified_ms
            .is_none_or(|ms| time(meta.modified()) == Some(ms))
}

fn time(value: std::io::Result<SystemTime>) -> Option<u64> {
    value
        .ok()?
        .duration_since(UNIX_EPOCH)
        .ok()?
        .as_millis()
        .try_into()
        .ok()
}

pub(super) fn content_type(bytes: &[u8], path: &Path) -> String {
    if bytes.is_empty() {
        return "Пустой файл".into();
    }
    if let Ok(format) = image::guess_format(bytes) {
        return format!("{format:?}");
    }
    for (signature, name) in [
        (&b"PK\x03\x04"[..], "ZIP"),
        (&b"PK\x05\x06"[..], "ZIP"),
        (&b"PK\x07\x08"[..], "ZIP"),
        (&b"MZ"[..], "MZ / возможный PE"),
        (&b"%PDF-"[..], "PDF"),
        (&b"\x7fELF"[..], "ELF"),
        (&b"7z\xbc\xaf\x27\x1c"[..], "7z"),
        (&b"Rar!\x1a\x07"[..], "RAR"),
    ] {
        if bytes.starts_with(signature) {
            return name.into();
        }
    }
    if bytes.starts_with(b"\xff\xfe") || bytes.starts_with(b"\xfe\xff") {
        return "Текст с UTF-16 BOM".into();
    }
    if let Ok(s) = std::str::from_utf8(bytes)
        && s.chars().all(|c| !c.is_control() || c.is_whitespace())
    {
        return "Текст UTF-8 (по началу файла)".into();
    }
    path.extension()
        .and_then(|x| x.to_str())
        .map_or("Не определён".into(), |x| {
            format!("Не определён · расширение .{x}")
        })
}

#[cfg(windows)]
pub(super) fn overview(
    path: &Path,
    expected: Option<crate::storage_index::IndexedStamp>,
) -> Result<Overview, Error> {
    use std::os::windows::{fs::MetadataExt, io::AsRawHandle};
    use windows::Win32::{Foundation::HANDLE, Storage::FileSystem::*};
    let entry =
        crate::cleanup_fs::open_storage_metadata(path, false).map_err(|e| files::file_error(&e))?;
    let metadata = entry.metadata().map_err(|e| files::file_error(&e))?;
    let attributes = metadata.file_attributes();
    if expected.is_some_and(|stamp| !matches_index(&metadata, stamp)) {
        return Err(files::changed());
    }
    let names = [
        (0x1, "Read-only"),
        (0x2, "Hidden"),
        (0x4, "System"),
        (0x20, "Archive"),
        (0x80, "Normal"),
        (0x100, "Temporary"),
        (0x200, "Sparse"),
        (0x400, "Reparse point"),
        (0x800, "Compressed"),
        (0x1000, "Offline"),
        (0x2000, "Not indexed"),
        (0x4000, "Encrypted"),
        (0x8000, "Integrity stream"),
        (0x20000, "No scrub"),
        (0x40000, "Recall on open"),
        (0x80000, "Pinned"),
        (0x100000, "Unpinned"),
        (0x400000, "Recall on data access"),
    ]
    .into_iter()
    .filter_map(|(flag, name)| (attributes & flag != 0).then_some(name))
    .collect();
    // Get fields independently; some file systems do not implement all information classes.
    let handle = HANDLE(entry.as_raw_handle());
    let standard: Option<FILE_STANDARD_INFO> = query(handle, FileStandardInfo);
    let id: Option<FILE_ID_INFO> = query(handle, FileIdInfo);
    let tag: Option<FILE_ATTRIBUTE_TAG_INFO> = query(handle, FileAttributeTagInfo);
    let reparse = tag.map(|t| t.ReparseTag).filter(|&x| x != 0);
    let needs_recall = attributes & (0x1000 | 0x40000 | 0x400000) != 0;
    let cloud = match (
        needs_recall,
        reparse.is_some_and(|x| x & 0xffff_0fff == 0x9000_001a),
    ) {
        (true, true) => Some("Облачная запись требует получения данных"),
        (false, true) => Some("Облачная запись"),
        (true, false) => Some("Данные помечены Offline/Recall"),
        _ => None,
    };
    let kind = if attributes & 0x400 != 0 || needs_recall {
        "Содержимое недоступно для безопасного чтения".to_owned()
    } else {
        match selected_open(path, expected) {
            Ok((mut file, stamp)) => {
                let mut prefix = Vec::new();
                (&mut file)
                    .take(512)
                    .read_to_end(&mut prefix)
                    .map_err(|e| files::file_error(&e))?;
                files::verify(&file, stamp)?;
                content_type(&prefix, path)
            }
            Err(error) if error.category == Category::Conflict => return Err(error),
            Err(_) => "Содержимое не удалось прочитать".into(),
        }
    };
    let file_id = id.map(|id| {
        id.FileId
            .Identifier
            .iter()
            .map(|b| format!("{b:02X}"))
            .collect()
    });
    Ok(Overview {
        name: path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned(),
        path: path.to_string_lossy().into_owned(),
        extension: path.extension().map(|x| x.to_string_lossy().into_owned()),
        kind,
        logical_size: metadata.len(),
        allocated: standard.and_then(|t| u64::try_from(t.AllocationSize).ok()),
        created: time(metadata.created()),
        modified: time(metadata.modified()),
        accessed: time(metadata.accessed()),
        attributes: names,
        link_count: standard.map(|t| t.NumberOfLinks),
        file_id,
        volume_id: id.map(|id| format!("{:016X}", id.VolumeSerialNumber)),
        reparse_tag: reparse.map(|tag| format!("0x{tag:08X}")),
        cloud,
    })
}

#[cfg(windows)]
pub(crate) fn query<T: Default>(
    handle: windows::Win32::Foundation::HANDLE,
    class: windows::Win32::Storage::FileSystem::FILE_INFO_BY_HANDLE_CLASS,
) -> Option<T> {
    let mut info = T::default();
    // Win32 writes only the structure associated with the information class.
    unsafe {
        windows::Win32::Storage::FileSystem::GetFileInformationByHandleEx(
            handle,
            class,
            (&mut info as *mut T).cast(),
            size_of::<T>() as u32,
        )
        .ok()?;
    }
    Some(info)
}

pub(super) fn selected_open(
    path: &Path,
    expected: Option<crate::storage_index::IndexedStamp>,
) -> Result<(File, files::Stamp), Error> {
    if let Some(size) = expected {
        return files::open(path, size, None);
    }
    let file =
        crate::cleanup_fs::open_indexed_storage_file(path).map_err(|e| files::file_error(&e))?;
    let stamp = files::stamp(&file)?;
    Ok((file, stamp))
}

pub(super) fn inspect(
    path: &Path,
    expected: Option<crate::storage_index::IndexedStamp>,
    section: Section,
) -> Result<Details, Error> {
    match section {
        Section::Overview => overview(path, expected).map(Details::Overview),
        Section::Security => {
            let file = crate::cleanup_fs::open_storage_metadata(path, true)
                .map_err(|e| files::file_error(&e))?;
            if let Some(indexed) = expected {
                let meta = file.metadata().map_err(|err| files::file_error(&err))?;
                if !matches_index(&meta, indexed) {
                    return Err(files::changed());
                }
            }
            file_security::read(&file).map(Details::Security)
        }
        Section::Executable => {
            #[cfg(windows)]
            let _parents = crate::cleanup_fs::pin_directories(
                path.parent().ok_or_else(|| {
                    Error::invalid(SOURCE, "У файла отсутствует родительская папка.")
                })?,
                true,
            )
            .map_err(|e| files::file_error(&e))?;
            let (file, stamp) = selected_open(path, expected)?;
            pe_metadata::inspect(file, path, stamp).map(Details::Executable)
        }
    }
}
#[cfg(not(windows))]
fn overview(_: &Path, _: Option<crate::storage_index::IndexedStamp>) -> Result<Overview, Error> {
    Err(Error::new(
        "file_details_unsupported",
        Category::Unsupported,
        SOURCE,
        "Свойства доступны в Windows.",
    ))
}

impl Details {
    pub(super) fn export(&self, out: &mut impl std::io::Write) -> Result<(), Error> {
        let json = serde_json::to_value(self).map_err(|_| {
            Error::new(
                "file_details_report",
                Category::InternalError,
                SOURCE,
                "Не удалось сформировать отчёт.",
            )
        })?;
        csv(out, &["Поле", "Значение"])?;
        if let Some(fields) = json.get("value").and_then(serde_json::Value::as_object) {
            for (key, value) in fields {
                if !value.is_null() {
                    csv(out, &[key, value.as_str().unwrap_or(&value.to_string())])?;
                }
            }
        }
        Ok(())
    }
}
