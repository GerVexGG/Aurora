pub(crate) mod app_folder;
mod archive_inspector;
pub(crate) mod digest;
mod duplicates;
pub(crate) mod file_commands;
mod file_compare;
pub(crate) mod file_details;
mod file_security;
mod files;
mod hashing;
mod image_cache;
pub(crate) mod image_commands;
mod image_hash;
mod image_metadata;
pub(crate) mod insights;
pub(crate) mod pe_metadata;
mod similar_images;
pub(crate) mod text_diff;
mod thumbnails;

use crate::{
    AppState,
    aurora_core::{
        self, CoreState,
        contracts::{Category, Error, Kind, Outcome},
        operations::Done,
        reports,
    },
    storage_index::StorageIndex,
};
use base64::{Engine, engine::general_purpose::STANDARD};
use files::{FileRow, SOURCE, file_error, open, resolve, verify};
use serde::Deserialize;
use std::{
    collections::VecDeque,
    io::Read,
    path::PathBuf,
    sync::{Arc, Mutex},
};
use tauri::{AppHandle, State};

struct Results<T>(Mutex<VecDeque<(String, Arc<T>)>>);

impl<T> Default for Results<T> {
    fn default() -> Self {
        Self(Mutex::new(VecDeque::new()))
    }
}

impl<T> Results<T> {
    fn put(&self, key: String, value: Arc<T>) -> Result<(), Error> {
        let mut items = self.0.lock().map_err(|_| cache_error())?;
        items.push_front((key, value));
        items.truncate(2);
        Ok(())
    }

    fn latest_matching(&self, matches: impl Fn(&T) -> bool) -> Result<Option<Arc<T>>, Error> {
        Ok(self
            .0
            .lock()
            .map_err(|_| cache_error())?
            .iter()
            .find(|(_, result)| matches(result))
            .map(|(_, result)| Arc::clone(result)))
    }

    fn get(&self, key: &str) -> Result<Arc<T>, Error> {
        if key.len() > 64 {
            return Err(Error::invalid(SOURCE, "Неверный идентификатор результата."));
        }
        self.0
            .lock()
            .map_err(|_| cache_error())?
            .iter()
            .find(|(id, _)| id == key)
            .map(|(_, result)| Arc::clone(result))
            .ok_or_else(|| {
                Error::new(
                    "result_expired",
                    Category::NotFound,
                    SOURCE,
                    "Результат вышел из кеша. Повторите операцию.",
                )
            })
    }
}

#[derive(Default)]
pub(crate) struct StorageTools {
    duplicates: Arc<Results<duplicates::Dataset>>,
    hashes: Arc<Results<hashing::HashBatch>>,
    similar: Arc<Results<similar_images::Results>>,
    images: Arc<image_cache::ImageCache>,
    picks: file_commands::Picks,
    comparisons: Arc<Results<file_compare::Summary>>,
    archives: Arc<Results<archive_inspector::Archive>>,
}

impl StorageTools {
    pub(crate) fn diagnostic_duplicates(&self, scan_id: u64) -> Option<(usize, u64, bool)> {
        let data = self
            .duplicates
            .latest_matching(|data| data.summary.scan_id == scan_id)
            .ok()??;
        Some((
            data.summary.groups,
            data.summary.copies,
            data.summary.index_partial,
        ))
    }
}

fn cache_error() -> Error {
    Error::new(
        "storage_cache",
        Category::InternalError,
        SOURCE,
        "Не удалось прочитать кеш анализа файлов.",
    )
}

fn current_index(state: &AppState, scan_id: u64) -> Result<Arc<StorageIndex>, Error> {
    state.storage_scanner.index(scan_id).map_err(|_| {
        Error::new(
            "storage_index_missing",
            Category::NotFound,
            SOURCE,
            "Снимок недоступен. Просканируйте папку или накопитель.",
        )
    })
}

#[tauri::command]
pub(crate) async fn storage_find_duplicates(
    app: AppHandle,
    state: State<'_, AppState>,
    core: State<'_, CoreState>,
    tools: State<'_, StorageTools>,
    scan_id: u64,
) -> Result<duplicates::Summary, Error> {
    let index = current_index(&state, scan_id)?;
    let cache = Arc::clone(&tools.duplicates);
    aurora_core::run(
        app,
        Arc::clone(&core.0),
        Kind::StorageDuplicates,
        true,
        move |ticket| {
            let Done {
                value,
                result,
                warnings,
            } = duplicates::find(&index, scan_id, ticket)?;
            let summary = value.summary.clone();
            cache.put(summary.result_id.clone(), Arc::new(value))?;
            Ok(Done {
                value: summary,
                result,
                warnings,
            })
        },
    )
    .await
    .map_err(|failure| failure.error)
}

#[tauri::command]
pub(crate) fn storage_duplicate_summary(
    tools: State<'_, StorageTools>,
    scan_id: u64,
) -> Result<Option<duplicates::Summary>, Error> {
    Ok(tools
        .duplicates
        .latest_matching(|data| data.summary.scan_id == scan_id)?
        .map(|data| data.summary.clone()))
}

#[tauri::command]
pub(crate) async fn storage_duplicate_page(
    state: State<'_, AppState>,
    tools: State<'_, StorageTools>,
    result_id: String,
    query: String,
    sort: duplicates::Sort,
    offset: usize,
) -> Result<duplicates::Page, Error> {
    let data = tools.duplicates.get(&result_id)?;
    let index = current_index(&state, data.summary.scan_id)?;
    aurora_core::background(move || data.page(&index, &query, sort, offset)).await
}

#[tauri::command]
pub(crate) async fn storage_duplicate_members(
    state: State<'_, AppState>,
    tools: State<'_, StorageTools>,
    result_id: String,
    key: usize,
    offset: usize,
) -> Result<Vec<FileRow>, Error> {
    let data = tools.duplicates.get(&result_id)?;
    let index = current_index(&state, data.summary.scan_id)?;
    aurora_core::background(move || data.members(&index, key, offset)).await
}

#[tauri::command]
pub(crate) async fn storage_hash_files(
    app: AppHandle,
    state: State<'_, AppState>,
    core: State<'_, CoreState>,
    tools: State<'_, StorageTools>,
    scan_id: u64,
    input: Vec<hashing::HashInput>,
) -> Result<hashing::HashBatch, Error> {
    let index = current_index(&state, scan_id)?;
    let cache = Arc::clone(&tools.hashes);
    aurora_core::run(
        app,
        Arc::clone(&core.0),
        Kind::StorageHash,
        true,
        move |ticket| {
            let Done {
                value,
                result,
                warnings,
            } = hashing::batch(&index, input, ticket)?;
            cache.put(value.result_id.clone(), Arc::new(value.clone()))?;
            Ok(Done {
                value,
                result,
                warnings,
            })
        },
    )
    .await
    .map_err(|failure| failure.error)
}

#[tauri::command]
pub(crate) async fn storage_preview_png(
    state: State<'_, AppState>,
    tools: State<'_, StorageTools>,
    result_id: String,
    key: usize,
    id: String,
) -> Result<String, Error> {
    let data = tools.duplicates.get(&result_id)?;
    let index = current_index(&state, data.summary.scan_id)?;
    aurora_core::background(move || {
        const MAX_BYTES: u64 = 2 * 1024 * 1024;
        let (path, size) = resolve(&index, &id)?;
        let unsupported = || {
            Error::new(
                "preview_unsupported",
                Category::Unsupported,
                SOURCE,
                "Предпросмотр доступен для PNG до 2 МиБ и 8 мегапикселей.",
            )
        };
        if !(33..=MAX_BYTES).contains(&size.bytes)
            || !path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("png"))
        {
            return Err(unsupported());
        }
        let (mut file, stamp) = open(&path, size, Some(data.member_stamp(key, &id)?))?;
        let mut header = [0u8; 24];
        file.read_exact(&mut header)
            .map_err(|error| file_error(&error))?;
        if &header[..16] != b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR" {
            return Err(unsupported());
        }
        let width = u32::from_be_bytes(header[16..20].try_into().unwrap_or_default());
        let height = u32::from_be_bytes(header[20..24].try_into().unwrap_or_default());
        if !(1..=8192).contains(&width)
            || !(1..=8192).contains(&height)
            || u64::from(width) * u64::from(height) > 8_000_000
        {
            return Err(unsupported());
        }
        let mut data = Vec::with_capacity(size.bytes as usize);
        data.extend_from_slice(&header);
        (&mut file)
            .take(MAX_BYTES - 24 + 1)
            .read_to_end(&mut data)
            .map_err(|error| file_error(&error))?;
        if data.len() as u64 != size.bytes {
            return Err(files::changed());
        }
        verify(&file, stamp)?;
        Ok(format!("data:image/png;base64,{}", STANDARD.encode(data)))
    })
    .await
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ExportKind {
    Duplicates,
    Hashes,
    SimilarImages,
}

#[tauri::command]
pub(crate) async fn storage_export_results(
    app: AppHandle,
    state: State<'_, AppState>,
    core: State<'_, CoreState>,
    tools: State<'_, StorageTools>,
    kind: ExportKind,
    result_id: String,
    directory: PathBuf,
) -> Result<PathBuf, Error> {
    let core = Arc::clone(&core.0);
    let result = match kind {
        ExportKind::Duplicates => {
            let data = tools.duplicates.get(&result_id)?;
            let index = current_index(&state, data.summary.scan_id)?;
            aurora_core::run(app, core, Kind::StorageExport, true, move |ticket| {
                let path = reports::export_csv(&directory, "duplicates", ticket, |output| {
                    files::write_index_scope(output)?;
                    data.write_report(&index, ticket, output)
                })?;
                Ok(Done::new(
                    path,
                    Outcome::counts("Отчёт о дубликатах сохранён.", data.summary.copies, 0, None),
                ))
            })
            .await
        }
        ExportKind::SimilarImages => {
            let data = tools.similar.get(&result_id)?;
            let index = current_index(&state, data.summary.scan_id)?;
            aurora_core::run(app, core, Kind::StorageExport, true, move |ticket| {
                let path = reports::export_csv(&directory, "similar-images", ticket, |output| {
                    files::write_index_scope(output)?;
                    data.export(&index, ticket, output)
                })?;
                Ok(Done::new(
                    path,
                    Outcome::counts(
                        "Отчёт о похожих изображениях сохранён.",
                        data.summary.groups as u64,
                        0,
                        None,
                    ),
                ))
            })
            .await
        }
        ExportKind::Hashes => {
            let data = tools.hashes.get(&result_id)?;
            aurora_core::run(app, core, Kind::StorageExport, true, move |ticket| {
                let path = reports::export_csv(&directory, "sha256", ticket, |output| {
                    files::write_index_scope(output)?;
                    data.write_report(ticket, output)
                })?;
                Ok(Done::new(
                    path,
                    Outcome::counts("Отчёт SHA‑256 сохранён.", data.rows.len() as u64, 0, None),
                ))
            })
            .await
        }
    };
    result.map_err(|failure| failure.error)
}
