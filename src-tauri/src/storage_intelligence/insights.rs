use super::{current_index, files::SOURCE};
use crate::{
    AppState,
    aurora_core::{
        self, CoreState,
        contracts::{Category, Error, Kind, Outcome},
        operations::Done,
        reports::{self, write_csv_record as csv},
    },
    storage_index::{ScanIssue, ScannedFolder, StorageIndex, child_id, unix_ms},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    io,
    path::{Path, PathBuf},
    sync::{Arc, atomic::Ordering},
    time::SystemTime,
};
use tauri::{AppHandle, State};

const PAGE: usize = 32;
const STALE_MS: u64 = 24 * 60 * 60 * 1000;
const MAX_RECHECK: usize = 4096;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum EmptyStatus {
    Empty,
    EmptyTree,
    AccessDenied,
    #[default]
    Partial,
    Changed,
    Nonempty,
}

pub(crate) fn indexed_empty(folder: &ScannedFolder) -> EmptyStatus {
    if !folder.readable {
        return if folder.incomplete {
            EmptyStatus::Partial
        } else {
            EmptyStatus::AccessDenied
        };
    }
    if folder.excluded_children
        || folder.incomplete
        || folder.folders.iter().any(|child| {
            matches!(
                child.empty_status,
                EmptyStatus::Partial | EmptyStatus::AccessDenied
            )
        })
    {
        return EmptyStatus::Partial;
    }
    if folder.file_count != 0
        || folder
            .folders
            .iter()
            .any(|child| child.empty_status == EmptyStatus::Nonempty)
    {
        return EmptyStatus::Nonempty;
    }
    if folder.folders.is_empty() {
        EmptyStatus::Empty
    } else {
        EmptyStatus::EmptyTree
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum View {
    Largest,
    Empty,
    Coverage,
    Extensions,
}

#[derive(Clone, Default, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub(crate) struct Filter {
    folder: String,
    query: String,
    extension: String,
    min: Option<u64>,
    max: Option<u64>,
    sort: String,
    status: String,
    offset: usize,
}

impl Filter {
    fn validate(&self) -> Result<(), Error> {
        if self.folder.len() > 16384
            || self.query.len() > 512
            || self.extension.len() > 100
            || self.offset > 20_000_000
            || self.min.zip(self.max).is_some_and(|(min, max)| min > max)
        {
            return Err(Error::invalid(
                SOURCE,
                "Проверьте границы и длину фильтров.",
            ));
        }
        Ok(())
    }
}

#[derive(Serialize)]
pub(crate) struct Page<T> {
    total: usize,
    rows: Vec<T>,
}

#[derive(Serialize)]
pub(crate) struct LargeRow {
    id: String,
    name: String,
    path: String,
    extension: String,
    bytes: u64,
    modified_ms: Option<u64>,
    allocated: Option<u64>,
    links: Option<u32>,
}

#[derive(Serialize)]
pub(crate) struct EmptyRow {
    id: String,
    path: String,
    status: EmptyStatus,
    modified_ms: Option<u64>,
}

#[derive(Serialize)]
pub(crate) struct ExtensionRow {
    extension: String,
    bytes: u64,
    files: u64,
}

#[derive(Serialize)]
pub(crate) struct Coverage {
    target: String,
    started_ms: u64,
    ended_ms: u64,
    elapsed_ms: u64,
    age_ms: u64,
    state: &'static str,
    partial: bool,
    files: u64,
    folders: u64,
    bytes: u64,
    counts: Vec<(ScanIssue, u64)>,
    page: Page<(String, ScanIssue)>,
}

#[derive(Serialize)]
#[serde(tag = "view", rename_all = "snake_case")]
pub(crate) enum Insights {
    Largest {
        scope_bytes: u64,
        scope_path: String,
        partial: bool,
        page: Page<LargeRow>,
    },
    Empty {
        page: Page<EmptyRow>,
    },
    Coverage {
        value: Coverage,
    },
    Extensions {
        page: Page<ExtensionRow>,
    },
}

fn not_found() -> Error {
    Error::new(
        "insights_folder_unavailable",
        Category::NotFound,
        SOURCE,
        "Папка отсутствует в этом снимке.",
    )
}

fn scoped_files<'a>(
    scope: &'a ScannedFolder,
    path: &Path,
    id: &str,
    mut visit: impl FnMut(
        &Path,
        &str,
        usize,
        &'a crate::storage_index::ScannedFile,
    ) -> Result<(), Error>,
) -> Result<(), Error> {
    walk(scope, path, id, |folder, path, id| {
        for (i, file) in folder.files.iter().enumerate() {
            visit(path, id, i, file)?;
        }
        Ok(())
    })
}

fn walk<'a>(
    scope: &'a ScannedFolder,
    path: &Path,
    id: &str,
    mut visit: impl FnMut(&'a ScannedFolder, &Path, &str) -> Result<(), Error>,
) -> Result<(), Error> {
    let mut path = path.to_path_buf();
    let mut id = id.to_owned();
    let mut folder = scope;
    let mut stack = Vec::new();
    loop {
        visit(folder, &path, &id)?;
        stack.push((folder.folders.iter().enumerate(), id.len()));
        loop {
            let Some((children, len)) = stack.last_mut() else {
                return Ok(());
            };
            id.truncate(*len);
            if let Some((i, child)) = children.next() {
                id = child_id(&id, i);
                path.push(child.name.as_ref());
                folder = child;
                break;
            }
            stack.pop();
            path.pop();
        }
    }
}

pub(crate) fn diagnostic_large_files(index: &crate::storage_index::StorageIndex) -> (usize, bool) {
    const LIMIT: usize = 50_000;
    let mut examined = 0;
    let mut large = 0;
    let visit = scoped_files(&index.root, &index.path, "r", |_, _, _, file| {
        if examined >= LIMIT {
            return Err(Error::cancelled(SOURCE));
        }
        examined += 1;
        large += usize::from(file.bytes >= 1024_u64.pow(3));
        Ok(())
    });
    (large, visit.is_err())
}

struct Candidate<'a> {
    folder: usize,
    position: usize,
    file: &'a crate::storage_index::ScannedFile,
}

pub(crate) struct RankedIndex {
    filter: Filter,
    folders: Vec<String>,
    matches: Vec<(usize, usize)>,
}

fn rank_files(
    scope: &ScannedFolder,
    root: &Path,
    filter: &Filter,
    check: &impl Fn() -> Result<(), Error>,
) -> Result<RankedIndex, Error> {
    let query = filter.query.trim().to_lowercase();
    let extension = filter
        .extension
        .trim()
        .trim_start_matches('.')
        .to_lowercase();
    let mut folders = Vec::<(PathBuf, String)>::new();
    let mut matches = Vec::new();
    let needs_full_path = query.contains(['/', '\\']);
    walk(scope, root, &filter.folder, |folder, path, id| {
        check()?;
        let folder_matches = !query.is_empty()
            && !needs_full_path
            && path.to_string_lossy().to_lowercase().contains(&query);
        for (position, file) in folder.files.iter().enumerate() {
            check()?;
            if file.bytes < filter.min.unwrap_or(0) || file.bytes > filter.max.unwrap_or(u64::MAX) {
                continue;
            }
            if !extension.is_empty()
                && Path::new(&file.name)
                    .extension()
                    .and_then(|value| value.to_str())
                    .is_none_or(|value| {
                        if extension.is_ascii() && value.is_ascii() {
                            !value.eq_ignore_ascii_case(&extension)
                        } else {
                            value.to_lowercase() != extension
                        }
                    })
            {
                continue;
            }
            if !query.is_empty() && !folder_matches {
                let matched = if needs_full_path {
                    path.join(file.name.as_ref())
                        .to_string_lossy()
                        .to_lowercase()
                        .contains(&query)
                } else {
                    file.name.to_string_lossy().to_lowercase().contains(&query)
                };
                if !matched {
                    continue;
                }
            }
            if folders.last().is_none_or(|(_, previous)| previous != id) {
                folders.push((path.to_path_buf(), id.to_owned()));
            }
            matches.push(Candidate {
                folder: folders.len() - 1,
                position,
                file,
            });
        }
        Ok(())
    })?;
    let by = |a: &Candidate, b: &Candidate| {
        (match filter.sort.as_str() {
            "size_asc" => a.file.bytes.cmp(&b.file.bytes),
            "modified" => b.file.modified_ms.cmp(&a.file.modified_ms),
            "path" => folders[a.folder]
                .0
                .cmp(&folders[b.folder].0)
                .then_with(|| a.file.name.cmp(&b.file.name)),
            _ => b.file.bytes.cmp(&a.file.bytes),
        })
        .then_with(|| (a.folder, a.position).cmp(&(b.folder, b.position)))
    };
    check()?;
    matches.sort_unstable_by(by);
    check()?;
    let mut filter = filter.clone();
    filter.offset = 0;
    Ok(RankedIndex {
        filter,
        folders: folders.into_iter().map(|(_, id)| id).collect(),
        matches: matches
            .into_iter()
            .map(|entry| (entry.folder, entry.position))
            .collect(),
    })
}

impl RankedIndex {
    fn matches_filter(&self, filter: &Filter) -> bool {
        let mut requested = filter.clone();
        requested.offset = 0;
        self.filter == requested
    }

    fn rows(
        &self,
        index: &StorageIndex,
        offset: usize,
        limit: usize,
        check: &impl Fn() -> Result<(), Error>,
        mut output: impl FnMut(LargeRow) -> Result<(), Error>,
    ) -> Result<usize, Error> {
        for &(folder, position) in self.matches.iter().skip(offset).take(limit) {
            check()?;
            let id = format!("{}/f{position}", self.folders[folder]);
            let (path, file) = index.file_stamp(&id).ok_or_else(not_found)?;
            let name = path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned();
            let (allocated, links) =
                file_allocation(&path, file.bytes, file.modified_ms).unwrap_or_default();
            output(LargeRow {
                id,
                name,
                extension: path
                    .extension()
                    .map(|ext| ext.to_string_lossy().to_lowercase())
                    .unwrap_or_default(),
                path: path.to_string_lossy().into_owned(),
                bytes: file.bytes,
                modified_ms: file.modified_ms,
                allocated,
                links,
            })?;
        }
        Ok(self.matches.len())
    }
}

fn largest_page(
    index: &StorageIndex,
    scope: &ScannedFolder,
    root: &Path,
    filter: &Filter,
    check: &impl Fn() -> Result<(), Error>,
) -> Result<Page<LargeRow>, Error> {
    let mut guard = loop {
        check()?;
        match index.largest.try_lock() {
            Ok(guard) => break guard,
            Err(std::sync::TryLockError::Poisoned(_)) => return Err(super::cache_error()),
            Err(std::sync::TryLockError::WouldBlock) => {
                std::thread::sleep(std::time::Duration::from_millis(10))
            }
        }
    };
    if guard
        .as_ref()
        .is_none_or(|ranked| !ranked.matches_filter(filter))
    {
        *guard = Some(rank_files(scope, root, filter, check)?);
    }
    let mut rows = Vec::new();
    let total = guard.as_ref().ok_or_else(super::cache_error)?.rows(
        index,
        filter.offset,
        PAGE,
        check,
        |row| {
            rows.push(row);
            Ok(())
        },
    )?;
    Ok(Page { rows, total })
}

fn file_allocation(
    path: &Path,
    bytes: u64,
    modified_ms: Option<u64>,
) -> Option<(Option<u64>, Option<u32>)> {
    use std::os::windows::{fs::MetadataExt, io::AsRawHandle};
    use windows::Win32::{Foundation::HANDLE, Storage::FileSystem::*};
    let handle = crate::cleanup_fs::open_storage_metadata(path, false).ok()?;
    let meta = handle.metadata().ok()?;
    if !meta.is_file()
        || meta.file_attributes() & (0x400 | 0x1000 | 0x40000 | 0x400000) != 0
        || meta.len() != bytes
        || meta.modified().ok().map(unix_ms) != modified_ms
    {
        return None;
    }
    let data: FILE_STANDARD_INFO =
        super::file_details::query(HANDLE(handle.as_raw_handle()), FileStandardInfo)?;
    Some((
        data.AllocationSize.try_into().ok(),
        Some(data.NumberOfLinks),
    ))
}

#[cfg(not(windows))]
fn file_allocation(_: &Path, _: u64, _: Option<u64>) -> Option<(Option<u64>, Option<u32>)> {
    None
}

fn empty_rows(
    index: &StorageIndex,
    scope: &ScannedFolder,
    root: &Path,
    filter: &Filter,
) -> Vec<EmptyRow> {
    let checks = index
        .empty_checks
        .lock()
        .map(|entries| entries.clone())
        .unwrap_or_default();
    let search = filter.query.trim().to_lowercase();
    let mut rows = Vec::new();
    let _: Result<(), Error> = walk(scope, root, &filter.folder, |folder, path, id| {
        let (status, modified_ms) = checks.get(id).map_or(
            (folder.empty_status, folder.modified_ms),
            |&(status, current)| (status, current.or(folder.modified_ms)),
        );
        let matches_status = match filter.status.as_str() {
            "" => status != EmptyStatus::Nonempty,
            "empty" => status == EmptyStatus::Empty,
            "empty_tree" => status == EmptyStatus::EmptyTree,
            "access_denied" => status == EmptyStatus::AccessDenied,
            "partial" => status == EmptyStatus::Partial,
            "changed" => status == EmptyStatus::Changed,
            _ => false,
        };
        if matches_status
            && (search.is_empty() || path.to_string_lossy().to_lowercase().contains(&search))
        {
            rows.push(EmptyRow {
                id: id.into(),
                path: path.to_string_lossy().into_owned(),
                status,
                modified_ms,
            });
        }
        Ok(())
    });
    rows.sort_unstable_by(|a, b| a.path.cmp(&b.path).then_with(|| a.id.cmp(&b.id)));
    rows
}

fn recheck(
    index: &StorageIndex,
    id: &str,
    ticket: &aurora_core::operations::Ticket,
) -> Result<EmptyRow, Error> {
    let (root, scope) = index.folder(id).ok_or_else(not_found)?;
    if scope.empty_status == EmptyStatus::Nonempty {
        return Err(Error::invalid(
            SOURCE,
            "Папка не входит в результаты проверки пустых папок.",
        ));
    }
    let mut status = scope.empty_status;
    let mut modified_ms = None;
    let mut pending = vec![(root.clone(), scope)];
    let mut visits = 0;
    while let Some((path, folder)) = pending.pop() {
        super::files::cancelled(ticket)?;
        visits += 1;
        if visits > MAX_RECHECK || pending.len() > MAX_RECHECK {
            status = EmptyStatus::Partial;
            break;
        }
        let result = verify_folder(&path, folder, ticket);
        match result {
            Ok(current) => {
                if path == root {
                    modified_ms = current;
                }
                pending.extend(
                    folder
                        .folders
                        .iter()
                        .map(|child| (path.join(child.name.as_ref()), child)),
                );
            }
            Err(result_status) => {
                status = result_status;
                break;
            }
        }
    }
    super::files::cancelled(ticket)?;
    Ok(EmptyRow {
        id: id.into(),
        path: root.to_string_lossy().into_owned(),
        status,
        modified_ms,
    })
}

#[cfg(windows)]
fn verify_folder(
    path: &Path,
    expected: &ScannedFolder,
    ticket: &aurora_core::operations::Ticket,
) -> Result<Option<u64>, EmptyStatus> {
    let map = |error: io::Error| match error.kind() {
        io::ErrorKind::PermissionDenied => EmptyStatus::AccessDenied,
        io::ErrorKind::NotFound => EmptyStatus::Changed,
        _ => EmptyStatus::Partial,
    };
    let metadata = std::fs::symlink_metadata(path).map_err(map)?;
    if !metadata.is_dir() || crate::metadata_is_reparse(&metadata) {
        return Err(EmptyStatus::Changed);
    }
    let pinned = crate::cleanup_fs::pin_directories(path, true).map_err(map)?;
    let handle = pinned.last().ok_or(EmptyStatus::Partial)?;
    let modified = || {
        handle
            .metadata()
            .and_then(|meta| meta.modified())
            .map(unix_ms)
            .ok()
    };
    let before = modified();
    if expected.modified_ms.is_some_and(|old| before != Some(old)) {
        return Err(EmptyStatus::Changed);
    }
    if expected.excluded_children || expected.incomplete {
        return Err(EmptyStatus::Partial);
    }
    let directory_names: std::collections::HashSet<_> = expected
        .folders
        .iter()
        .map(|child| child.name.as_ref())
        .collect();
    let mut children = 0;
    for item in std::fs::read_dir(path).map_err(map)? {
        if ticket.cancelled() {
            return Err(EmptyStatus::Partial);
        }
        let entry = item.map_err(map)?;
        let kind = entry.file_type().map_err(map)?;
        if !kind.is_dir() || !directory_names.contains(entry.file_name().as_os_str()) {
            return Err(EmptyStatus::Changed);
        }
        children += 1;
    }
    if children != expected.folders.len() || modified() != before {
        return Err(EmptyStatus::Changed);
    }
    if !expected.readable {
        return Err(EmptyStatus::Changed);
    }
    Ok(before)
}

#[cfg(not(windows))]
fn verify_folder(
    _: &Path,
    _: &ScannedFolder,
    _: &aurora_core::operations::Ticket,
) -> Result<Option<u64>, EmptyStatus> {
    Err(EmptyStatus::Partial)
}

fn extensions(
    scope: &ScannedFolder,
    root: &Path,
    filter: &Filter,
) -> Result<Vec<ExtensionRow>, Error> {
    let mut sizes = HashMap::<String, (u64, u64)>::new();
    scoped_files(scope, root, &filter.folder, |_, _, _, file| {
        let ext = Path::new(&file.name)
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or_default()
            .to_lowercase();
        let row = sizes.entry(ext).or_default();
        row.0 = row.0.saturating_add(file.bytes);
        row.1 += 1;
        Ok(())
    })?;
    let mut rows: Vec<_> = sizes
        .into_iter()
        .map(|(extension, (bytes, files))| ExtensionRow {
            extension,
            bytes,
            files,
        })
        .collect();
    rows.sort_unstable_by(|a, b| {
        b.bytes
            .cmp(&a.bytes)
            .then_with(|| a.extension.cmp(&b.extension))
    });
    Ok(rows)
}

fn paginate<T>(rows: Vec<T>, offset: usize) -> Page<T> {
    Page {
        total: rows.len(),
        rows: rows.into_iter().skip(offset).take(PAGE).collect(),
    }
}

fn coverage(index: &StorageIndex, offset: usize) -> Coverage {
    let coverage = &index.coverage;
    let age_ms = unix_ms(SystemTime::now()).saturating_sub(coverage.end_ms);
    Coverage {
        target: index.path.to_string_lossy().into_owned(),
        started_ms: coverage.start_ms,
        ended_ms: coverage.end_ms,
        elapsed_ms: coverage.elapsed_ms,
        age_ms,
        state: if age_ms >= STALE_MS {
            "stale"
        } else if index.is_partial {
            "partial"
        } else {
            "complete"
        },
        partial: index.is_partial,
        files: index.root.file_count,
        folders: coverage.dirs,
        bytes: index.root.bytes,
        counts: ScanIssue::ALL.into_iter().zip(coverage.counts).collect(),
        page: Page {
            total: coverage.samples.len(),
            rows: coverage
                .samples
                .iter()
                .skip(offset)
                .take(PAGE)
                .cloned()
                .collect(),
        },
    }
}

#[tauri::command]
pub(crate) async fn storage_insights_page(
    state: State<'_, AppState>,
    scan_id: u64,
    view: View,
    filter: Filter,
) -> Result<Insights, Error> {
    filter.validate()?;
    let index = current_index(&state, scan_id)?;
    let coordinator = Arc::clone(&state.storage_scanner);
    let revision = matches!(view, View::Largest)
        .then(|| index.page_revision.fetch_add(1, Ordering::AcqRel) + 1);
    aurora_core::background(move || {
        let check = || {
            if revision.is_some_and(|rev| index.page_revision.load(Ordering::Acquire) != rev)
                || !coordinator.index_is_current(scan_id)
            {
                return Err(Error::cancelled(SOURCE));
            }
            Ok(())
        };
        check()?;
        let offset = filter.offset;
        let (root, scope) = index.folder(&filter.folder).ok_or_else(not_found)?;
        let result = match view {
            View::Largest => Insights::Largest {
                scope_bytes: scope.bytes,
                scope_path: root.to_string_lossy().into_owned(),
                partial: index.is_partial,
                page: largest_page(&index, scope, &root, &filter, &check)?,
            },
            View::Empty => Insights::Empty {
                page: paginate(empty_rows(&index, scope, &root, &filter), offset),
            },
            View::Coverage => Insights::Coverage {
                value: coverage(&index, offset),
            },
            View::Extensions => Insights::Extensions {
                page: paginate(extensions(scope, &root, &filter)?, offset),
            },
        };
        check()?;
        Ok(result)
    })
    .await
}

#[tauri::command]
pub(crate) async fn storage_insights_recheck(
    app: AppHandle,
    state: State<'_, AppState>,
    core: State<'_, CoreState>,
    scan_id: u64,
    id: String,
) -> Result<EmptyRow, Error> {
    let index = current_index(&state, scan_id)?;
    aurora_core::run(
        app,
        Arc::clone(&core.0),
        Kind::StorageInsights,
        true,
        move |ticket| {
            ticket.progress("Перепроверка папки", None);
            let row = recheck(&index, &id, ticket)?;
            ticket.freeze("Публикация проверки папки")?;
            let mut checks = index
                .empty_checks
                .lock()
                .map_err(|_| super::cache_error())?;
            if checks.len() < MAX_RECHECK || checks.contains_key(&row.id) {
                checks.insert(row.id.clone(), (row.status, row.modified_ms));
            }
            Ok(Done::new(
                row,
                Outcome::counts("Состояние папки перепроверено.", 1, 0, None),
            ))
        },
    )
    .await
    .map_err(|failure| failure.error)
}

#[tauri::command]
pub(crate) async fn storage_insights_export(
    app: AppHandle,
    state: State<'_, AppState>,
    core: State<'_, CoreState>,
    scan_id: u64,
    view: View,
    filter: Filter,
    directory: PathBuf,
) -> Result<PathBuf, Error> {
    filter.validate()?;
    let index = current_index(&state, scan_id)?;
    aurora_core::run(
        app,
        Arc::clone(&core.0),
        Kind::StorageExport,
        true,
        move |ticket| {
            let (root, scope) = index.folder(&filter.folder).ok_or_else(not_found)?;
            ticket.progress("Подготовка отчёта по снимку", None);
            let check = || super::files::cancelled(ticket);
            let report = reports::export_csv(&directory, "storage-insights", ticket, |out| {
                match view {
                    View::Largest => {
                        csv(
                            out,
                            &[
                                "Путь",
                                "Расширение",
                                "Логический размер, Б",
                                "Изменён (Unix мс)",
                                "Выделено, Б",
                                "Hard links",
                                "Доля, %",
                                "Покрытие индекса",
                            ],
                        )?;
                        let coverage = if index.is_partial {
                            "Частичный индекс"
                        } else {
                            "Полный в рамках правил"
                        };
                        rank_files(scope, &root, &filter, &check)?.rows(
                            &index,
                            0,
                            usize::MAX,
                            &check,
                            |row| {
                                let share = if scope.bytes == 0 {
                                    String::new()
                                } else {
                                    format!("{:.4}", 100.0 * row.bytes as f64 / scope.bytes as f64)
                                };
                                csv(
                                    out,
                                    &[
                                        &row.path,
                                        &row.extension,
                                        &row.bytes.to_string(),
                                        &optional(row.modified_ms),
                                        &optional(row.allocated),
                                        &optional(row.links),
                                        &share,
                                        coverage,
                                    ],
                                )
                            },
                        )?;
                    }
                    View::Empty => {
                        csv(out, &["Путь", "Изменён (Unix мс)", "Статус снимка"])?;
                        for row in empty_rows(&index, scope, &root, &filter) {
                            check()?;
                            csv(
                                out,
                                &[
                                    &row.path,
                                    &optional(row.modified_ms),
                                    &format!("{:?}", row.status),
                                ],
                            )?;
                        }
                    }
                    View::Coverage => {
                        csv(out, &["Тип", "Значение", "Количество / путь"])?;
                        let info = coverage(&index, 0);
                        for (label, value) in [
                            ("Область", info.target),
                            ("Состояние", info.state.into()),
                            ("Начато (Unix мс)", info.started_ms.to_string()),
                            ("Завершено (Unix мс)", info.ended_ms.to_string()),
                            ("Длительность, мс", info.elapsed_ms.to_string()),
                            ("Файлы", info.files.to_string()),
                            ("Папки", info.folders.to_string()),
                            ("Логический размер, Б", info.bytes.to_string()),
                        ] {
                            csv(out, &["Сводка", label, &value])?;
                        }
                        for (reason, count) in info.counts {
                            let reason =
                                serde_json::to_value(reason).map_err(|_| super::cache_error())?;
                            csv(
                                out,
                                &[
                                    "Причина",
                                    reason.as_str().unwrap_or_default(),
                                    &count.to_string(),
                                ],
                            )?;
                        }
                        for (path, reason) in &index.coverage.samples {
                            check()?;
                            let reason =
                                serde_json::to_value(reason).map_err(|_| super::cache_error())?;
                            csv(out, &["Пример", reason.as_str().unwrap_or_default(), path])?;
                        }
                    }
                    View::Extensions => {
                        csv(out, &["Расширение", "Файлы", "Логический размер, Б"])?;
                        for row in extensions(scope, &root, &filter)? {
                            check()?;
                            csv(
                                out,
                                &[
                                    &row.extension,
                                    &row.files.to_string(),
                                    &row.bytes.to_string(),
                                ],
                            )?;
                        }
                    }
                }
                Ok(())
            })?;
            Ok(Done::new(
                report,
                Outcome::counts("Отчёт анализа накопителя сохранён.", 1, 0, None),
            ))
        },
    )
    .await
    .map_err(|failure| failure.error)
}

fn optional<T: ToString>(value: Option<T>) -> String {
    value.map(|x| x.to_string()).unwrap_or_default()
}

#[test]
fn empty_index_requires_complete_enumeration_and_no_excluded_children() {
    let empty = ScannedFolder {
        readable: true,
        ..Default::default()
    };
    assert_eq!(indexed_empty(&empty), EmptyStatus::Empty);
    let parent = ScannedFolder {
        readable: true,
        folders: Box::new([ScannedFolder {
            readable: true,
            empty_status: EmptyStatus::Empty,
            ..Default::default()
        }]),
        ..Default::default()
    };
    assert_eq!(indexed_empty(&parent), EmptyStatus::EmptyTree);
    let omitted = ScannedFolder {
        excluded_children: true,
        ..parent
    };
    assert_eq!(indexed_empty(&omitted), EmptyStatus::Partial);
    assert_eq!(
        indexed_empty(&ScannedFolder::default()),
        EmptyStatus::AccessDenied
    );
}

#[test]
fn largest_uses_snapshot_data_and_boundary_in_both_sort_directions() {
    use crate::storage_index::ScannedFile;
    let scope = ScannedFolder {
        files: Box::new([
            ScannedFile {
                name: std::ffi::OsStr::new("small.txt").into(),
                bytes: 100,
                ..Default::default()
            },
            ScannedFile {
                name: std::ffi::OsStr::new("large.txt").into(),
                bytes: 900,
                ..Default::default()
            },
            ScannedFile {
                name: std::ffi::OsStr::new("separate.bin").into(),
                bytes: 1000,
                ..Default::default()
            },
        ]),
        ..Default::default()
    };
    let index = StorageIndex {
        path: PathBuf::from("no-access-in-unit-test"),
        root: scope,
        is_partial: false,
        coverage: Default::default(),
        empty_checks: Default::default(),
        largest: Default::default(),
        page_revision: Default::default(),
    };
    for (sort, expected) in [("size_desc", vec![900, 100]), ("size_asc", vec![100, 900])] {
        let filter = Filter {
            min: Some(100),
            max: Some(900),
            sort: sort.into(),
            extension: "TXT".into(),
            ..Default::default()
        };
        let page = largest_page(&index, &index.root, &index.path, &filter, &|| Ok(())).unwrap();
        let bytes: Vec<_> = page.rows.iter().map(|row| row.bytes).collect();
        let total = page.total;
        assert_eq!(total, 2);
        assert_eq!(bytes, expected);
    }
}

#[test]
fn largest_reuses_ranked_unicode_index_across_pages_and_abandons_cancelled_refresh() {
    use crate::storage_index::ScannedFile;
    let count = 10_500;
    let root = ScannedFolder {
        files: (0..count)
            .map(|i| ScannedFile {
                name: std::ffi::OsString::from(format!("файл-{i:05}.txt")).into_boxed_os_str(),
                bytes: 32,
                ..Default::default()
            })
            .collect(),
        ..Default::default()
    };
    let index = StorageIndex {
        path: PathBuf::from("fixture-only"),
        root,
        is_partial: true,
        coverage: Default::default(),
        largest: Default::default(),
        page_revision: Default::default(),
        empty_checks: Default::default(),
    };
    let visits = std::cell::Cell::new(0);
    let check = || {
        visits.set(visits.get() + 1);
        Ok(())
    };
    let mut filter = Filter::default();
    let first = largest_page(&index, &index.root, &index.path, &filter, &check).unwrap();
    assert_eq!(first.total, count);
    assert!(visits.get() >= count);
    filter.offset = 32;
    visits.set(0);
    let next = largest_page(&index, &index.root, &index.path, &filter, &check).unwrap();
    assert!(visits.get() < 100);
    assert_eq!(first.rows[31].name, "файл-00031.txt");
    assert_eq!(next.rows[0].name, "файл-00032.txt");
    filter.query = "другой".into();
    visits.set(0);
    let cancel = || {
        check()?;
        if visits.get() > 5 {
            Err(Error::cancelled(SOURCE))
        } else {
            Ok(())
        }
    };
    assert!(largest_page(&index, &index.root, &index.path, &filter, &cancel).is_err());
    assert_eq!(
        largest_page(&index, &index.root, &index.path, &filter, &check)
            .unwrap()
            .total,
        0
    );
}

#[cfg(all(test, windows))]
fn profile_memory() -> (usize, usize, usize) {
    use std::ffi::c_void;
    #[repr(C)]
    struct ProcessMemory {
        length: u32,
        page_faults: u32,
        peak_working_set: usize,
        working_set: usize,
        quota_peak_paged: usize,
        quota_paged: usize,
        quota_peak_nonpaged: usize,
        quota_nonpaged: usize,
        pagefile: usize,
        peak_pagefile: usize,
        private_usage: usize,
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentProcess() -> *mut c_void;
        fn K32GetProcessMemoryInfo(
            process: *mut c_void,
            data: *mut ProcessMemory,
            size: u32,
        ) -> i32;
    }
    // The buffers and the handle stay valid for this local, read-only query.
    let mut counters: ProcessMemory = unsafe { std::mem::zeroed() };
    counters.length = size_of::<ProcessMemory>() as u32;
    let ok =
        unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &mut counters, counters.length) };
    assert_ne!(ok, 0, "could not query process memory");
    (
        counters.private_usage,
        counters.working_set,
        counters.peak_working_set,
    )
}

#[test]
#[ignore = "explicit synthetic Phase 08B.4 performance measurement"]
fn phase_08b4_storage_profile() {
    use crate::{IndexBudget, storage_index::ScannedFile};
    use std::sync::atomic::Ordering;

    let selected: Option<usize> = std::env::var("AURORA_SYNTHETIC_SIZE")
        .ok()
        .map(|value| value.parse().unwrap());
    assert!(
        selected.is_none_or(|size| [10_000, 50_000, 100_000, 250_000, 251_000].contains(&size))
    );
    #[cfg(windows)]
    let initial_memory = profile_memory();
    for count in [10_000, 50_000, 100_000, 250_000, 251_000] {
        if selected.is_some_and(|size| size != count) {
            continue;
        }
        for trial in 0..7 {
            let start = std::time::Instant::now();
            let budget = IndexBudget::default();
            let files: Box<[_]> = (0..count)
                .map_while(|i| {
                    let name = std::ffi::OsString::from(format!("fixture-{i:06}.txt"));
                    budget.reserve(&name).then(|| ScannedFile {
                        name: name.into_boxed_os_str(),
                        bytes: (i * 17 % 103) as u64,
                        modified_ms: Some(i as u64),
                    })
                })
                .collect();
            let count_indexed = files.len();
            let estimated =
                crate::MAX_INDEX_ESTIMATED_BYTES - budget.estimated_bytes.load(Ordering::Relaxed);
            let modeled =
                std::mem::size_of_val(&*files) + files.iter().map(|f| f.name.len()).sum::<usize>();
            let root = ScannedFolder {
                files,
                readable: true,
                file_count: count_indexed as u64,
                ..Default::default()
            };
            let index = StorageIndex {
                path: PathBuf::from("phase-08b4-synthetic-absent"),
                root,
                is_partial: count != count_indexed,
                coverage: Default::default(),
                largest: Default::default(),
                page_revision: Default::default(),
                empty_checks: Default::default(),
            };
            let index_us = start.elapsed().as_micros();
            let mut filter = Filter::default();
            let time = std::time::Instant::now();
            let first =
                largest_page(&index, &index.root, &index.path, &filter, &|| Ok(())).unwrap();
            let first_us = time.elapsed().as_micros();
            let page_bytes = serde_json::to_vec(&first).unwrap().len();
            filter.offset = PAGE;
            let time = std::time::Instant::now();
            let next = largest_page(&index, &index.root, &index.path, &filter, &|| Ok(())).unwrap();
            let next_us = time.elapsed().as_micros();
            assert_ne!(first.rows[0].id, next.rows[0].id);
            filter.sort = "size_asc".into();
            filter.query = "fixture-000".into();
            let time = std::time::Instant::now();
            let filtered =
                largest_page(&index, &index.root, &index.path, &filter, &|| Ok(())).unwrap();
            let filter_us = time.elapsed().as_micros();
            assert_eq!(filtered.total, 1000);
            let visits = std::cell::Cell::new(0);
            let time = std::time::Instant::now();
            let cancelled = rank_files(&index.root, &index.path, &filter, &|| {
                visits.set(visits.get() + 1);
                if visits.get() == 257 {
                    Err(Error::cancelled(SOURCE))
                } else {
                    Ok(())
                }
            });
            let cancel_us = time.elapsed().as_micros();
            assert!(cancelled.is_err());
            drop(first);
            drop(next);
            drop(filtered);
            #[cfg(windows)]
            let retained = profile_memory();
            drop(index);
            #[cfg(windows)]
            if selected.is_some() {
                let released = profile_memory();
                println!(
                    "08B4_MEMORY {count},{trial},{},{},{},{},{},{},{}",
                    initial_memory.0,
                    initial_memory.1,
                    retained.0,
                    retained.1,
                    released.0,
                    released.1,
                    released.2
                );
            }
            println!(
                "08B4_STORAGE {count},{trial},{count_indexed},{estimated},{modeled},{page_bytes},{index_us},{first_us},{next_us},{filter_us},{cancel_us}"
            );
        }
    }
}
