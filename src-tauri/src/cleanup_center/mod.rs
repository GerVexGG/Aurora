use crate::{
    aurora_core::{
        self, CoreState,
        contracts::{Category, Error, Kind, Outcome},
        operations::{Done, Ticket},
    },
    cleanup_fs::{self, plan},
    storage_intelligence::{StorageTools, file_commands},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashSet},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tauri::{AppHandle, State};

mod categories;
pub(crate) mod inspectors;
mod windows_components;
use categories::{Mode, Spec};

fn invalid(message: &str) -> Error {
    Error::invalid("cleanup", message)
}
fn stale() -> Error {
    Error::new(
        "cleanup_preview_expired",
        Category::Conflict,
        "cleanup",
        "Откройте новый предварительный анализ.",
    )
}
fn cancelled(job: &Ticket) -> Result<(), Error> {
    if job.cancelled() {
        Err(Error::cancelled("cleanup"))
    } else {
        Ok(())
    }
}

#[derive(Default)]
pub(crate) struct Plans(Mutex<Option<Arc<Plan>>>, Mutex<Option<LeftoverSummary>>);

type LeftoverSummary = (u64, usize, usize, bool);
struct Plan {
    id: String,
    started: Instant,
    categories: Vec<Bucket>,
    objects: Vec<Address>,
}
struct Bucket {
    spec: Spec,
    roots: Vec<plan::RootPlan>,
}
#[derive(Clone, Copy)]
struct Address {
    category: usize,
    root: usize,
    item: usize,
}
impl Plan {
    fn object(&self, i: usize) -> Option<(&Bucket, &plan::RootPlan, &plan::Candidate)> {
        let a = *self.objects.get(i)?;
        let b = &self.categories[a.category];
        let root = &b.roots[a.root];
        Some((b, root, &root.candidates[a.item]))
    }
}
impl Plans {
    pub(crate) fn diagnostic_leftovers(&self) -> Option<LeftoverSummary> {
        *self.1.lock().ok()?
    }

    pub(crate) fn diagnostic_preview(&self) -> Option<(u64, usize)> {
        let cache = self.0.lock().ok()?;
        let plan = cache.as_ref()?;
        let age = plan.started.elapsed();
        (age < Duration::from_secs(900)).then_some((age.as_millis() as u64, plan.objects.len()))
    }

    fn get(&self, id: &str) -> Result<Arc<Plan>, Error> {
        self.0
            .lock()
            .map_err(|_| stale())?
            .as_ref()
            .filter(|p| p.id == id && p.started.elapsed() < Duration::from_secs(900))
            .cloned()
            .ok_or_else(stale)
    }
    fn consume(&self, id: &str) -> Result<(), Error> {
        let mut current = self.0.lock().map_err(|_| stale())?;
        if current
            .as_ref()
            .is_none_or(|p| p.id != id || p.started.elapsed() >= Duration::from_secs(900))
        {
            return Err(stale());
        }
        *current = None;
        Ok(())
    }
}
#[derive(Clone, Serialize)]
struct CategorySummary {
    id: &'static str,
    name: &'static str,
    description: &'static str,
    paths_hint: &'static str,
    requires_admin: bool,
    mode: Mode,
    kind: &'static str,
    effect: &'static str,
    min_age_days: u64,
    elapsed_ms: u64,
    files_count: u64,
    size_bytes: u64,
    allocated_bytes: Option<u64>,
    estimate_bytes: u64,
    eligible_count: u64,
    coverage: &'static str,
    skipped: cleanup_fs::Skipped,
    partial: bool,
}
#[derive(Serialize)]
pub(crate) struct Preview {
    id: String,
    categories: Vec<CategorySummary>,
    elapsed_ms: u64,
}
fn merge(a: &mut cleanup_fs::Skipped, b: &cleanup_fs::Skipped) {
    a.access += b.access;
    a.busy += b.busy;
    a.protected += b.protected;
    a.error += b.error;
    a.changed += b.changed;
    a.missing += b.missing;
    a.unverified += b.unverified;
    a.duplicate += b.duplicate;
}
#[tauri::command]
pub(crate) async fn scan_cleanup_targets(
    app: AppHandle,
    core: State<'_, CoreState>,
    state: State<'_, Arc<Plans>>,
) -> Result<Preview, Error> {
    let state = Arc::clone(state.inner());
    aurora_core::run(
        app,
        Arc::clone(&core.0),
        Kind::CleanupPreview,
        true,
        move |job| {
            let start = Instant::now();
            let specs = categories::specs();
            let mut cached = Plan {
                id: job.id().into(),
                started: start,
                categories: vec![],
                objects: vec![],
            };
            let mut summaries = Vec::with_capacity(specs.len());
            let mut scan = plan::Scan::default();
            let token = job.token();
            let elevated = crate::check_is_elevated_admin();
            let total = specs.len();
            for (category, mut spec) in specs.into_iter().enumerate() {
                cancelled(job)?;
                job.progress(
                    "Анализ категорий очистки",
                    Some((category * 100 / total) as u8),
                );
                let category_start = Instant::now();
                let mut summary = CategorySummary {
                    id: spec.id,
                    name: spec.name,
                    description: spec.description,
                    paths_hint: spec.paths_hint,
                    requires_admin: spec.requires_admin,
                    mode: spec.mode(),
                    kind: spec.kind(),
                    effect: spec.effect(),
                    min_age_days: spec.age().as_secs() / 86400,
                    elapsed_ms: 0,
                    files_count: 0,
                    size_bytes: 0,
                    allocated_bytes: Some(0),
                    estimate_bytes: 0,
                    eligible_count: 0,
                    coverage: "complete",
                    skipped: cleanup_fs::Skipped::default(),
                    partial: false,
                };
                let mut observed = false;
                if spec.id == "recycle_bin" {
                    summary.allocated_bytes = None;
                    match recycle_summary() {
                        Some((count, bytes)) => {
                            observed = true;
                            summary.files_count = count;
                            summary.size_bytes = bytes;
                        }
                        None => summary.partial = true,
                    }
                }
                let mut roots = Vec::new();
                let deadline =
                    (start + Duration::from_secs(30)).min(Instant::now() + Duration::from_secs(6));
                if spec.id == "browser_cache" {
                    let (paths, discovery) = categories::browser_caches(&spec.dirs, || {
                        !job.cancelled() && Instant::now() < deadline
                    });
                    observed = discovery.checked > 0;
                    spec.dirs = paths;
                    summary.partial = discovery.partial;
                    merge(&mut summary.skipped, &discovery.skipped);
                } else if spec.dirs.is_empty() && spec.id != "recycle_bin" {
                    summary.partial = true;
                }
                for path in &spec.dirs {
                    cancelled(job)?;
                    if Instant::now() >= deadline {
                        summary.partial = true;
                        break;
                    }
                    if !spec.accepts(path, path, true) {
                        summary.skipped.protected += 1;
                        continue;
                    }
                    let root = plan::preview(
                        path,
                        plan::Scope {
                            recursive: spec.recursive(),
                            age: spec.age(),
                            cancel: Some(&token),
                            deadline,
                            budget: 20000,
                        },
                        |p, dir| spec.accepts(path, p, dir),
                        &mut scan,
                    );
                    observed |= !root.partial
                        && root.skipped.access + root.skipped.error + root.skipped.busy == 0;
                    merge(&mut summary.skipped, &root.skipped);
                    summary.partial |= root.partial
                        || root.skipped.access + root.skipped.error + root.skipped.busy > 0;
                    for (item, f) in root.candidates.iter().enumerate() {
                        cached.objects.push(Address {
                            category,
                            root: roots.len(),
                            item,
                        });
                        summary.files_count += 1;
                        summary.size_bytes += f.bytes();
                        *summary.allocated_bytes.get_or_insert(0) += f.allocated();
                        if f.single_link()
                            && summary.mode == Mode::Delete
                            && (!spec.requires_admin || elevated)
                        {
                            summary.estimate_bytes += f.allocated();
                            summary.eligible_count += 1;
                        }
                    }
                    roots.push(root);
                }
                summary.coverage = match (summary.partial, observed || summary.files_count > 0) {
                    (true, false) => "unavailable",
                    (true, true) => "partial",
                    (false, _) if summary.files_count == 0 => "empty",
                    (false, _) => "complete",
                };
                if summary.coverage == "unavailable" {
                    summary.allocated_bytes = None;
                }
                summary.elapsed_ms = category_start.elapsed().as_millis() as u64;
                summaries.push(summary);
                cached.categories.push(Bucket { spec, roots });
            }
            let skipped = summaries
                .iter()
                .map(|s| s.skipped.access + s.skipped.busy + s.skipped.error)
                .sum();
            let mut result = Done::new(
                Preview {
                    id: cached.id.clone(),
                    categories: summaries,
                    elapsed_ms: start.elapsed().as_millis() as u64,
                },
                Outcome::counts(
                    "Предварительный анализ завершён.",
                    cached.objects.len() as u64,
                    skipped,
                    None,
                ),
            );
            if result.value.categories.iter().any(|s| s.partial) {
                result
                    .warnings
                    .push("Некоторые категории проверены частично.".into());
            }
            job.freeze("Публикация списка файлов")?;
            *state.0.lock().map_err(|_| stale())? = Some(Arc::new(cached));
            Ok(result)
        },
    )
    .await
    .map_err(|e| e.error)
}
#[derive(Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Sort {
    #[default]
    Size,
    Path,
    Age,
}
#[derive(Deserialize)]
pub(crate) struct PageOptions {
    category: Option<String>,
    query: String,
    sort: Sort,
    offset: usize,
}
#[derive(Serialize)]
struct Item {
    id: usize,
    category: &'static str,
    name: String,
    logical: u64,
    allocated: u64,
    age_seconds: Option<u64>,
    eligible: bool,
    reason: &'static str,
}
#[derive(Serialize)]
pub(crate) struct Page {
    items: Vec<Item>,
    total: usize,
}
#[tauri::command]
pub(crate) async fn cleanup_page(
    state: State<'_, Arc<Plans>>,
    preview: String,
    options: PageOptions,
) -> Result<Page, Error> {
    if options.query.chars().count() > 150 || options.offset > 40000 {
        return Err(invalid("Неверный фильтр списка файлов."));
    }
    let saved = state.get(&preview)?;
    aurora_core::background(move || {
        if options
            .category
            .as_ref()
            .is_some_and(|id| !saved.categories.iter().any(|b| b.spec.id == id))
        {
            return Err(invalid("Категория не найдена."));
        }
        let term = options.query.trim().to_lowercase();
        let elevated = crate::check_is_elevated_admin();
        let mut items: Vec<_> = saved
            .objects
            .iter()
            .enumerate()
            .filter_map(|(i, _)| {
                let (bucket, _, file) = saved.object(i)?;
                if options
                    .category
                    .as_ref()
                    .is_some_and(|id| bucket.spec.id != id)
                {
                    return None;
                }
                let name = file.relative().display().to_string();
                if !term.is_empty() && !name.to_lowercase().contains(&term) {
                    return None;
                }
                let eligible = file.single_link()
                    && bucket.spec.mode() == Mode::Delete
                    && (!bucket.spec.requires_admin || elevated);
                Some(Item {
                    id: i,
                    category: bucket.spec.id,
                    name,
                    logical: file.bytes(),
                    allocated: file.allocated(),
                    age_seconds: file.age_seconds,
                    eligible,
                    reason: if !file.single_link() {
                        "У файла несколько жёстких ссылок"
                    } else if eligible {
                        "Условия категории соблюдены"
                    } else {
                        "Доступен предварительный анализ"
                    },
                })
            })
            .collect();
        match options.sort {
            Sort::Size => items.sort_by_key(|r| (std::cmp::Reverse(r.allocated), r.id)),
            Sort::Age => items.sort_by_key(|r| (std::cmp::Reverse(r.age_seconds), r.id)),
            Sort::Path => items.sort_by(|a, b| a.name.cmp(&b.name).then(a.id.cmp(&b.id))),
        }
        Ok(Page {
            total: items.len(),
            items: items.into_iter().skip(options.offset).take(40).collect(),
        })
    })
    .await
}
#[tauri::command]
pub(crate) async fn cleanup_inspect_file(
    state: State<'_, Arc<Plans>>,
    tools: State<'_, StorageTools>,
    preview: String,
    id: usize,
) -> Result<file_commands::Picked, Error> {
    let plans = Arc::clone(&state);
    let validate = Arc::new(move || {
        let saved = plans.get(&preview)?;
        let (_, root, file) = saved.object(id).ok_or_else(stale)?;
        plan::pin_for_inspector(root, file).map_err(|_| stale())
    });
    let initial = Arc::clone(&validate);
    let file = aurora_core::background(move || {
        let (_chain, file) = initial()?;
        cleanup_fs::final_path(&file).map_err(|_| stale())
    })
    .await?;
    file_commands::remember_verified_pick(&tools, file, Some(validate))
}
#[derive(Serialize)]
struct CategoryResult {
    id: &'static str,
    name: &'static str,
    deleted: u64,
    logical_bytes: u64,
    allocated_bytes: u64,
    skipped: cleanup_fs::Skipped,
}
#[derive(Serialize)]
pub(crate) struct Report {
    id: String,
    requested: u64,
    deleted: u64,
    logical_bytes: u64,
    allocated_bytes: u64,
    unprocessed: u64,
    cancelled: bool,
    elapsed_ms: u64,
    drive_changes: Vec<DriveChange>,
    categories: Vec<CategoryResult>,
}
#[derive(Serialize)]
struct DriveChange {
    drive: String,
    before: u64,
    after: u64,
}
fn recycle_summary() -> Option<(u64, u64)> {
    use windows::{
        Win32::UI::Shell::{SHQUERYRBINFO, SHQueryRecycleBinW},
        core::PCWSTR,
    };
    let mut value = SHQUERYRBINFO {
        cbSize: std::mem::size_of::<SHQUERYRBINFO>() as u32,
        ..Default::default()
    };
    unsafe { SHQueryRecycleBinW(PCWSTR::null(), &mut value) }.ok()?;
    Some((
        u64::try_from(value.i64NumItems).ok()?,
        u64::try_from(value.i64Size).ok()?,
    ))
}
fn free(path: &Path) -> Option<u64> {
    use std::os::windows::ffi::OsStrExt;
    use windows::{Win32::Storage::FileSystem::GetDiskFreeSpaceExW, core::PCWSTR};
    let wide: Vec<_> = path.as_os_str().encode_wide().chain([0]).collect();
    let mut free = 0;
    unsafe { GetDiskFreeSpaceExW(PCWSTR(wide.as_ptr()), None, None, Some(&mut free)) }.ok()?;
    Some(free)
}
fn drive(file: &Path) -> Option<PathBuf> {
    let mut prefix = PathBuf::from(file.components().next()?.as_os_str());
    prefix.push(r"\");
    Some(prefix)
}
fn selected(
    plan: &Plan,
    ids: Vec<String>,
    file_id: Option<usize>,
    elevated: bool,
) -> Result<BTreeMap<(usize, usize), Vec<usize>>, Error> {
    let picked: HashSet<_> = ids.into_iter().collect();
    if picked.is_empty()
        || picked.iter().any(|id| {
            !plan.categories.iter().any(|bucket| {
                bucket.spec.id == id
                    && bucket.spec.mode() == Mode::Delete
                    && (!bucket.spec.requires_admin || elevated)
            })
        })
    {
        return Err(invalid(
            "Выбрана неизвестная категория или категория без права удаления.",
        ));
    }
    if let Some(id) = file_id
        && plan
            .object(id)
            .is_none_or(|(b, _, f)| !picked.contains(b.spec.id) || !f.single_link())
    {
        return Err(invalid("Объект недоступен в выбранной категории."));
    }
    let mut groups = BTreeMap::<_, Vec<_>>::new();
    for (i, a) in plan.objects.iter().enumerate() {
        let b = &plan.categories[a.category];
        if file_id.is_none_or(|id| id == i)
            && picked.contains(b.spec.id)
            && b.roots[a.root].candidates[a.item].single_link()
        {
            groups.entry((a.category, a.root)).or_default().push(a.item);
        }
    }
    if groups.is_empty() {
        return Err(invalid("В снимке нет доступных файлов для удаления."));
    }
    Ok(groups)
}
#[tauri::command]
pub(crate) async fn execute_cleanup(
    app: AppHandle,
    core: State<'_, CoreState>,
    state: State<'_, Arc<Plans>>,
    preview: String,
    category_ids: Vec<String>,
    file_id: Option<usize>,
    confirmed: bool,
) -> Result<Report, Error> {
    if !confirmed || category_ids.len() > 16 {
        return Err(invalid(
            "Подтвердите удаление файлов из предварительного снимка.",
        ));
    }
    let saved = state.get(&preview)?;
    let groups = selected(
        &saved,
        category_ids,
        file_id,
        crate::check_is_elevated_admin(),
    )?;
    let state = Arc::clone(state.inner());
    aurora_core::run(
        app,
        Arc::clone(&core.0),
        Kind::CleanupExecute,
        true,
        move |job| {
            cancelled(job)?;
            state.consume(&preview)?;
            let start = Instant::now();
            let token = job.token();
            let requested = groups.values().map(|x| x.len() as u64).sum::<u64>();
            let disks = groups
                .iter()
                .filter_map(|(&(b, r), items)| {
                    drive(saved.categories[b].roots[r].candidates[items[0]].path())
                })
                .collect::<HashSet<_>>();
            let before: Vec<_> = disks
                .into_iter()
                .filter_map(|d| free(&d).map(|before| (d, before)))
                .collect();
            let mut report = Report {
                id: job.id().into(),
                requested,
                deleted: 0,
                logical_bytes: 0,
                allocated_bytes: 0,
                unprocessed: 0,
                cancelled: false,
                elapsed_ms: 0,
                drive_changes: vec![],
                categories: vec![],
            };
            let mut progress = 0u64;
            let mut categories = BTreeMap::new();
            for ((b, r), items) in groups {
                if job.cancelled() {
                    break;
                }
                let bucket = &saved.categories[b];
                let root = &bucket.roots[r];
                let outcome = plan::apply(
                    root,
                    &items,
                    &token,
                    |f| {
                        bucket
                            .spec
                            .dirs
                            .iter()
                            .any(|root| bucket.spec.accepts(root, f, false))
                    },
                    || {
                        job.progress(
                            "Проверка и удаление подтверждённых файлов",
                            Some((progress * 100 / requested) as u8),
                        );
                        progress += 1;
                    },
                );
                let s = categories.entry(b).or_insert(CategoryResult {
                    id: bucket.spec.id,
                    name: bucket.spec.name,
                    deleted: 0,
                    logical_bytes: 0,
                    allocated_bytes: 0,
                    skipped: cleanup_fs::Skipped::default(),
                });
                s.deleted += outcome.files;
                s.logical_bytes += outcome.logical;
                s.allocated_bytes += outcome.allocated;
                merge(&mut s.skipped, &outcome.skipped);
                report.deleted += outcome.files;
                report.logical_bytes += outcome.logical;
                report.allocated_bytes += outcome.allocated;
            }
            report.categories = categories.into_values().collect();
            let skipped: u64 = report.categories.iter().map(|r| r.skipped.total()).sum();
            report.unprocessed = requested.saturating_sub(report.deleted + skipped);
            report.cancelled = job.cancelled();
            report.drive_changes = before
                .into_iter()
                .filter_map(|(d, before)| {
                    free(&d).map(|after| DriveChange {
                        drive: d.display().to_string(),
                        before,
                        after,
                    })
                })
                .collect();
            report.elapsed_ms = start.elapsed().as_millis() as u64;
            if report.deleted > 0 {
                crate::settings::record_cleanup(report.logical_bytes);
            }
            let mut done = Done::new(
                report,
                Outcome::counts("Проверка результата очистки завершена.", 0, 0, None),
            );
            done.result = Outcome::counts(
                "Проверка результата очистки завершена.",
                done.value.deleted,
                skipped + done.value.unprocessed,
                Some(done.value.logical_bytes),
            );
            if done.value.cancelled {
                done.warnings.push(
                    "Очистка прервана. Подтверждённые удаления отражены в результате.".into(),
                );
            }
            if skipped > 0 {
                done.warnings
                    .push("Часть объектов изменилась, пропущена или недоступна.".into());
            }
            Ok(done)
        },
    )
    .await
    .map_err(|e| e.error)
}
