use super::{
    StorageTools, archive_inspector, current_index, file_compare, file_details,
    files::{self, SOURCE},
    text_diff,
};
use crate::{
    AppState,
    aurora_core::{
        self, CoreState,
        contracts::{Category, Error, Kind, Outcome},
        operations::Done,
        reports,
    },
};
use serde::{Deserialize, Serialize};
use std::{
    collections::VecDeque,
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
};
use tauri::{AppHandle, State};

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(crate) enum Input {
    Indexed { scan_id: u64, id: String },
    Picked { key: u64 },
}

#[derive(Default)]
pub(super) struct Picks {
    counter: AtomicU64,
    files: Mutex<VecDeque<(u64, PickEntry)>>,
}
type PickGuard = (Vec<std::fs::File>, std::fs::File);
type ValidatePick = Arc<dyn Fn() -> Result<PickGuard, Error> + Send + Sync>;
#[derive(Clone)]
struct PickEntry {
    path: PathBuf,
    validate: Option<ValidatePick>,
}

fn expired_pick() -> Error {
    Error::new(
        "selection_expired",
        Category::NotFound,
        SOURCE,
        "Выберите файл снова.",
    )
}

fn selected(tools: &StorageTools, key: u64) -> Result<PickEntry, Error> {
    let saved = tools.picks.files.lock().map_err(|_| super::cache_error())?;
    saved
        .iter()
        .find(|(id, _)| *id == key)
        .map(|(_, entry)| entry.clone())
        .ok_or_else(expired_pick)
}

#[derive(Serialize)]
pub(crate) struct Picked {
    key: u64,
    path: String,
    name: String,
}

fn source(
    app: &AppState,
    tools: &StorageTools,
    input: Input,
) -> Result<(PathBuf, Option<crate::storage_index::IndexedStamp>), Error> {
    match input {
        Input::Indexed { scan_id, id } => {
            let idx = current_index(app, scan_id)?;
            let (path, size) = files::resolve(&idx, &id)?;
            Ok((path, Some(size)))
        }
        Input::Picked { key } => {
            let entry = selected(tools, key)?;
            if entry.validate.is_some() {
                return Err(Error::invalid(
                    SOURCE,
                    "Выбор из снимка очистки доступен в Инспекторе.",
                ));
            }
            Ok((entry.path, None))
        }
    }
}

#[tauri::command]
pub(crate) async fn storage_compare_pick(
    app: AppHandle,
    tools: State<'_, StorageTools>,
) -> Result<Vec<Picked>, Error> {
    let chosen = crate::archive::pick_files_with_title(app, "Выберите файлы для сравнения")
        .await
        .map_err(|_| {
            Error::new(
                "file_picker",
                Category::InternalError,
                SOURCE,
                "Не удалось открыть диалог выбора.",
            )
        })?;
    if chosen.len() > 2 {
        return Err(Error::invalid(SOURCE, "Выберите один или два файла."));
    }
    chosen
        .into_iter()
        .map(|path| remember_pick(&tools, PathBuf::from(path)))
        .collect()
}

pub(crate) fn remember_pick(tools: &StorageTools, path: PathBuf) -> Result<Picked, Error> {
    remember_verified_pick(tools, path, None)
}

pub(crate) fn remember_verified_pick(
    tools: &StorageTools,
    path: PathBuf,
    validate: Option<ValidatePick>,
) -> Result<Picked, Error> {
    let mut stored = tools.picks.files.lock().map_err(|_| super::cache_error())?;
    let key = tools.picks.counter.fetch_add(1, Ordering::Relaxed) + 1;
    let name = path
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    let display = path.to_string_lossy().into_owned();
    stored.push_front((key, PickEntry { path, validate }));
    stored.truncate(16);
    Ok(Picked {
        key,
        path: display,
        name,
    })
}

fn inspector_source(
    state: &AppState,
    tools: &StorageTools,
    input: Input,
) -> Result<
    (
        PathBuf,
        Option<crate::storage_index::IndexedStamp>,
        Option<ValidatePick>,
    ),
    Error,
> {
    if let Input::Picked { key } = input {
        let entry = selected(tools, key)?;
        return Ok((entry.path, None, entry.validate));
    }
    let (path, stamp) = source(state, tools, input)?;
    Ok((path, stamp, None))
}

#[tauri::command]
pub(crate) async fn storage_file_details(
    state: State<'_, AppState>,
    tools: State<'_, StorageTools>,
    input: Input,
    section: file_details::Section,
) -> Result<file_details::Details, Error> {
    let (path, expected, validate) = inspector_source(&state, &tools, input)?;
    aurora_core::background(move || {
        let _pins = validate.map(|verify| verify()).transpose()?;
        file_details::inspect(&path, expected, section)
    })
    .await
}

#[tauri::command]
pub(crate) async fn storage_details_export(
    app: AppHandle,
    state: State<'_, AppState>,
    core: State<'_, CoreState>,
    tools: State<'_, StorageTools>,
    input: Input,
    section: file_details::Section,
    directory: PathBuf,
) -> Result<PathBuf, Error> {
    let (path, expected, validate) = inspector_source(&state, &tools, input)?;
    aurora_core::run(
        app,
        Arc::clone(&core.0),
        Kind::StorageExport,
        true,
        move |ticket| {
            let _pins = validate.map(|verify| verify()).transpose()?;
            let data = file_details::inspect(&path, expected, section)?;
            let report = reports::export_csv(&directory, "file-details", ticket, |out| {
                if expected.is_some() {
                    files::write_index_scope(out)?;
                }
                data.export(out)
            })?;
            Ok(Done::new(
                report,
                Outcome::counts("Отчёт свойств файла сохранён.", 1, 0, None),
            ))
        },
    )
    .await
    .map_err(|e| e.error)
}

#[derive(Deserialize)]
pub(crate) struct Compare {
    left: Input,
    right: Input,
    mode: file_compare::Mode,
    sha: bool,
    options: text_diff::Options,
}

#[tauri::command]
pub(crate) async fn storage_file_compare(
    app: AppHandle,
    state: State<'_, AppState>,
    core: State<'_, CoreState>,
    tools: State<'_, StorageTools>,
    request: Compare,
) -> Result<file_compare::Summary, Error> {
    let (a, asize) = source(&state, &tools, request.left)?;
    let (b, bsize) = source(&state, &tools, request.right)?;
    let cache = Arc::clone(&tools.comparisons);
    aurora_core::run(
        app,
        Arc::clone(&core.0),
        Kind::StorageCompare,
        true,
        move |ticket| {
            let (left, la) = file_details::selected_open(&a, asize)?;
            let (right, lb) = file_details::selected_open(&b, bsize)?;
            let Done {
                mut value,
                result,
                mut warnings,
            } = file_compare::compare(
                (left, la, &a),
                (right, lb, &b),
                request.mode,
                request.sha,
                request.options,
                ticket,
            )?;
            value.indexed_source = asize.is_some() || bsize.is_some();
            if value.indexed_source {
                warnings.push(files::INDEX_SCOPE.into());
            }
            cache.put(value.result_id.clone(), Arc::new(value.clone()))?;
            Ok(Done {
                value,
                result,
                warnings,
            })
        },
    )
    .await
    .map_err(|e| e.error)
}

#[tauri::command]
pub(crate) async fn storage_compare_export(
    app: AppHandle,
    core: State<'_, CoreState>,
    tools: State<'_, StorageTools>,
    result_id: String,
    directory: PathBuf,
) -> Result<PathBuf, Error> {
    let data = tools.comparisons.get(&result_id)?;
    aurora_core::run(
        app,
        Arc::clone(&core.0),
        Kind::StorageExport,
        true,
        move |ticket| {
            let report =
                reports::export_csv(&directory, "file-compare", ticket, |out| data.export(out))?;
            Ok(Done::new(
                report,
                Outcome::counts("Отчёт сравнения сохранён.", 2, 0, None),
            ))
        },
    )
    .await
    .map_err(|e| e.error)
}

#[tauri::command]
pub(crate) async fn storage_zip_inspect(
    app: AppHandle,
    state: State<'_, AppState>,
    core: State<'_, CoreState>,
    tools: State<'_, StorageTools>,
    input: Input,
) -> Result<archive_inspector::Summary, Error> {
    let (path, size) = source(&state, &tools, input)?;
    let cache = Arc::clone(&tools.archives);
    aurora_core::run(
        app,
        Arc::clone(&core.0),
        Kind::StorageZipInspect,
        true,
        move |ticket| {
            let (file, stamp) = file_details::selected_open(&path, size)?;
            let Done {
                mut value,
                result,
                mut warnings,
            } = archive_inspector::inspect(file, &path, stamp, ticket)?;
            value.summary.indexed_source = size.is_some();
            if value.summary.indexed_source {
                warnings.push(files::INDEX_SCOPE.into());
            }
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
    .map_err(|e| e.error)
}

#[tauri::command]
pub(crate) async fn storage_zip_page(
    tools: State<'_, StorageTools>,
    result_id: String,
    filter: archive_inspector::Filter,
) -> Result<archive_inspector::Page, Error> {
    let data = tools.archives.get(&result_id)?;
    aurora_core::background(move || data.page(filter)).await
}

#[tauri::command]
pub(crate) async fn storage_zip_export(
    app: AppHandle,
    core: State<'_, CoreState>,
    tools: State<'_, StorageTools>,
    result_id: String,
    directory: PathBuf,
) -> Result<PathBuf, Error> {
    let data = tools.archives.get(&result_id)?;
    aurora_core::run(
        app,
        Arc::clone(&core.0),
        Kind::StorageExport,
        true,
        move |ticket| {
            let report = reports::export_csv(&directory, "zip-inspector", ticket, |out| {
                data.export(ticket, out)
            })?;
            Ok(Done::new(
                report,
                Outcome::counts(
                    "Отчёт о центральном каталоге ZIP сохранён.",
                    (data.summary.files + data.summary.directories) as u64,
                    0,
                    None,
                ),
            ))
        },
    )
    .await
    .map_err(|e| e.error)
}
