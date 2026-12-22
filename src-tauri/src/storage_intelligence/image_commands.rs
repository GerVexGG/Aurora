use super::{
    StorageTools, current_index, files, image_hash, image_metadata, similar_images, thumbnails,
};
use crate::{
    AppState,
    aurora_core::{
        self, CoreState,
        contracts::{Error, Kind, Outcome},
        operations::Done,
        reports,
    },
};
use std::{path::PathBuf, sync::Arc};
use tauri::{AppHandle, State};

#[tauri::command]
pub(crate) async fn storage_similar_search(
    app: AppHandle,
    state: State<'_, AppState>,
    core: State<'_, CoreState>,
    tools: State<'_, StorageTools>,
    scan_id: u64,
    scope: String,
    threshold: u32,
) -> Result<similar_images::Summary, Error> {
    let index = current_index(&state, scan_id)?;
    let results = Arc::clone(&tools.similar);
    let cache = Arc::clone(&tools.images);
    aurora_core::run(
        app,
        Arc::clone(&core.0),
        Kind::StorageSimilarImages,
        true,
        move |ticket| {
            let Done {
                value,
                result,
                warnings,
            } = similar_images::search(&index, &cache, scan_id, scope, threshold, ticket)?;
            let summary = value.summary.clone();
            results.put(summary.result_id.clone(), Arc::new(value))?;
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
pub(crate) fn storage_similar_summary(
    tools: State<'_, StorageTools>,
    scan_id: u64,
) -> Result<Option<similar_images::Summary>, Error> {
    Ok(tools
        .similar
        .latest_matching(|data| data.summary.scan_id == scan_id)?
        .map(|data| data.summary.clone()))
}

#[tauri::command]
pub(crate) async fn storage_similar_page(
    state: State<'_, AppState>,
    tools: State<'_, StorageTools>,
    result_id: String,
    filter: similar_images::Filter,
) -> Result<similar_images::Page, Error> {
    let result = tools.similar.get(&result_id)?;
    let index = current_index(&state, result.summary.scan_id)?;
    aurora_core::background(move || result.page(&index, filter)).await
}

#[tauri::command]
pub(crate) async fn storage_similar_members(
    state: State<'_, AppState>,
    tools: State<'_, StorageTools>,
    result_id: String,
    group: usize,
    offset: usize,
) -> Result<Vec<similar_images::Row>, Error> {
    let result = tools.similar.get(&result_id)?;
    let index = current_index(&state, result.summary.scan_id)?;
    aurora_core::background(move || result.members(&index, group, offset)).await
}

#[tauri::command]
pub(crate) async fn storage_image_preview(
    state: State<'_, AppState>,
    tools: State<'_, StorageTools>,
    result_id: String,
    id: String,
    size: thumbnails::Size,
) -> Result<String, Error> {
    let result = tools.similar.get(&result_id)?;
    let index = current_index(&state, result.summary.scan_id)?;
    let cache = Arc::clone(&tools.images);
    aurora_core::background(move || {
        let (path, expected_size) = files::resolve(&index, &id)?;
        let (file, stamp) = files::open(&path, expected_size, Some(result.stamp(&id)?))?;
        let thumbnail = matches!(size, thumbnails::Size::Thumbnail);
        if thumbnail && let Some(data) = cache.thumbnail(stamp) {
            files::verify(&file, stamp)?;
            return Ok(data);
        }
        let data = image_hash::guarded(|| thumbnails::make(&file, stamp, size))?;
        if thumbnail {
            cache.put_thumbnail(stamp, data.clone());
        }
        Ok(data)
    })
    .await
}

#[tauri::command]
pub(crate) async fn storage_image_metadata(
    state: State<'_, AppState>,
    scan_id: u64,
    id: String,
) -> Result<image_metadata::Metadata, Error> {
    let index = current_index(&state, scan_id)?;
    aurora_core::background(move || {
        let (path, expected) = files::resolve(&index, &id)?;
        let (file, stamp) = files::open(&path, expected, None)?;
        image_hash::guarded(|| image_metadata::inspect(&file, stamp))
    })
    .await
}

#[tauri::command]
pub(crate) async fn storage_metadata_export(
    app: AppHandle,
    state: State<'_, AppState>,
    core: State<'_, CoreState>,
    scan_id: u64,
    id: String,
    directory: PathBuf,
    sensitive: bool,
) -> Result<PathBuf, Error> {
    let index = current_index(&state, scan_id)?;
    aurora_core::run(
        app,
        Arc::clone(&core.0),
        Kind::StorageExport,
        true,
        move |ticket| {
            let (path, expected) = files::resolve(&index, &id)?;
            let (file, stamp) = files::open(&path, expected, None)?;
            let data = image_hash::guarded(|| {
                files::cancelled(ticket)?;
                image_metadata::inspect(&file, stamp)
            })?;
            let saved = reports::export_csv(&directory, "image-metadata", ticket, |output| {
                files::write_index_scope(output)?;
                data.export(sensitive, output)
            })?;
            Ok(Done::new(
                saved,
                Outcome::counts("Отчёт о метаданных изображения сохранён.", 1, 0, None),
            ))
        },
    )
    .await
    .map_err(|failure| failure.error)
}
