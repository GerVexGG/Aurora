use crate::{
    app_manager::Apps,
    aurora_core::{
        self, CoreState,
        contracts::{Category, Error, Kind, Outcome, ReportFormat},
        operations::{Done, Ticket},
        reports,
    },
    storage_intelligence::{StorageTools, app_folder, file_commands},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};
use tauri::{AppHandle, State};

mod dependencies;
mod events;
mod scm;
mod snapshots;
#[derive(Default)]
pub(crate) struct Services {
    inventory: Mutex<Option<Arc<scm::Inventory>>>,
}
fn error(code: &str, category: Category, message: &str) -> Error {
    Error::new(code, category, "services", message)
}
fn invalid(message: &str) -> Error {
    Error::invalid("services", message)
}
fn lost() -> Error {
    error(
        "service_inventory_expired",
        Category::NotFound,
        "Обновите список служб.",
    )
}
fn check(ticket: &Ticket) -> Result<(), Error> {
    if ticket.cancelled() {
        Err(Error::cancelled("services"))
    } else {
        Ok(())
    }
}
pub(crate) struct CleanupTarget {
    pub name: String,
    pub path: PathBuf,
    pub state: &'static str,
}
pub(crate) fn diagnostic_counts(ticket: &Ticket) -> Result<(usize, usize, usize, bool), Error> {
    let inv = scm::collect(ticket)?;
    let rows: Vec<_> = inv.rows.iter().filter(|r| !r.driver).collect();
    let errors = rows
        .iter()
        .filter(|r| {
            r.state == 1 && (r.exit != 0 || r.specific != 0) && !matches!(r.exit, 1062 | 1077)
        })
        .count();
    let manual = rows
        .iter()
        .filter(|r| r.state == 1 && r.start == Some(3))
        .count();
    Ok((
        rows.len(),
        errors,
        manual,
        inv.partial || rows.iter().any(|r| r.config_error.is_some()),
    ))
}

impl Services {
    pub(crate) fn cleanup_targets(
        &self,
        ticket: &Ticket,
    ) -> Result<(Vec<CleanupTarget>, bool), Error> {
        let Some(cache) = self.inventory.lock().map_err(|_| lost())?.clone() else {
            return Ok((vec![], true));
        };
        let manager = scm::manager(false)?;
        let mut partial = cache.partial;
        let mut targets = Vec::new();
        let mut probed = HashMap::new();
        for row in cache.rows.iter().filter(|row| !row.driver) {
            check(ticket)?;
            let Ok(paths) = scm::target_paths(&manager, &row.name) else {
                partial = true;
                continue;
            };
            for path in paths.into_iter().flatten() {
                if targets
                    .iter()
                    .any(|t: &CleanupTarget| t.name == row.name && t.path == path)
                {
                    continue;
                }
                let state = *probed.entry(path.clone()).or_insert_with(|| {
                    let inspected = require_fixed_service_drive(&path).and_then(|()| {
                        crate::cleanup_fs::open_storage_metadata(&path, false)
                            .and_then(|file| file.metadata())
                            .map_err(|e| Error::io("services", &e))
                    });
                    match inspected {
                        Ok(m) if m.is_file() && !crate::metadata_is_reparse(&m) => "present",
                        Err(e) if e.category == Category::NotFound => "missing",
                        _ => "unavailable",
                    }
                });
                if state != "present" {
                    targets.push(CleanupTarget {
                        name: row.name.clone(),
                        path,
                        state,
                    });
                }
            }
        }
        Ok((targets, partial))
    }

    fn get(&self, revision: &str) -> Result<Arc<scm::Inventory>, Error> {
        self.inventory
            .lock()
            .map_err(|_| lost())?
            .as_ref()
            .filter(|i| i.revision == revision)
            .cloned()
            .ok_or_else(lost)
    }
}
fn row(inv: &scm::Inventory, name: &str) -> Result<scm::Row, Error> {
    inv.rows
        .iter()
        .find(|row| row.name == name)
        .cloned()
        .ok_or_else(lost)
}
#[tauri::command]
pub(crate) async fn services_cached(
    state: State<'_, Arc<Services>>,
) -> Result<Option<Arc<scm::Inventory>>, Error> {
    Ok(state.inventory.lock().map_err(|_| lost())?.clone())
}
#[tauri::command]
pub(crate) async fn services_inventory(
    app: AppHandle,
    core: State<'_, CoreState>,
    state: State<'_, Arc<Services>>,
) -> Result<Arc<scm::Inventory>, Error> {
    let state = Arc::clone(state.inner());
    aurora_core::run(
        app,
        Arc::clone(&core.0),
        Kind::ServicesInventory,
        true,
        move |ticket| {
            let inv = Arc::new(scm::collect(ticket)?);
            let skipped = inv.rows.iter().filter(|r| r.config_error.is_some()).count();
            ticket.freeze("Публикация списка служб")?;
            *state.inventory.lock().map_err(|_| lost())? = Some(inv.clone());
            let mut done = Done::new(
                inv.clone(),
                Outcome::counts(
                    "Инвентаризация служб завершена.",
                    inv.rows.len() as u64,
                    skipped as u64,
                    None,
                ),
            );
            if skipped > 0 || inv.partial {
                done.warnings
                    .push("Часть конфигураций SCM недоступна.".into());
            }
            Ok(done)
        },
    )
    .await
    .map_err(|e| e.error)
}
#[derive(Serialize)]
pub(crate) struct Details {
    row: scm::Row,
    config: Option<scm::Config>,
    findings: Vec<Finding>,
}
#[derive(Serialize)]
struct Finding {
    title: &'static str,
    evidence: String,
    source: &'static str,
    confidence: &'static str,
    action: &'static str,
}
fn finding(
    title: &'static str,
    evidence: String,
    source: &'static str,
    confidence: &'static str,
    action: &'static str,
) -> Finding {
    Finding {
        title,
        evidence,
        source,
        confidence,
        action,
    }
}
fn require_fixed_service_drive(p: &Path) -> Result<(), Error> {
    let disk = p
        .components()
        .next()
        .ok_or_else(|| invalid("Диск отсутствует."))?;
    let root: Vec<u16> = disk
        .as_os_str()
        .to_string_lossy()
        .encode_utf16()
        .chain([92, 0])
        .collect();
    use windows::{Win32::Storage::FileSystem::GetDriveTypeW, core::PCWSTR};
    if unsafe { GetDriveTypeW(PCWSTR(root.as_ptr())) } != 3 {
        return Err(invalid(
            "Проверка доступна для локального фиксированного диска.",
        ));
    }
    Ok(())
}
fn safe_path(p: &Path) -> Result<std::fs::File, Error> {
    require_fixed_service_drive(p)?;
    crate::cleanup_fs::open_indexed_storage_file(p).map_err(|e| Error::io("services", &e))
}
#[tauri::command]
pub(crate) async fn services_details(
    state: State<'_, Arc<Services>>,
    revision: String,
    name: String,
) -> Result<Details, Error> {
    let inv = state.get(&revision)?;
    let original = row(&inv, &name)?;
    aurora_core::background(move || {
        let manager = scm::manager(false)?;
        let mut selected = scm::status(&manager, &original).unwrap_or_else(|_| original.clone());
        let config = scm::config(&manager, &mut selected, true)
            .map_err(|e| {
                selected.config_error = Some(e.code);
            })
            .ok();
        let mut findings = Vec::new();
        if selected.exit != 0 && selected.exit != 1077 && selected.state == 1 {
            findings.push(finding(
                "SCM сообщает ошибку завершения",
                format!("Win32 {} · код службы {}", selected.exit, selected.specific),
                "QueryServiceStatusEx",
                "Высокая для кода",
                "Сверьте код и недавние события SCM.",
            ));
        }
        if let Some(conf) = &config {
            if let Some(path) = conf.dll.as_ref().or(conf.path.as_ref())
                && let Err(issue) = safe_path(path)
            {
                let missing = issue.category == Category::NotFound;
                findings.push(finding(
                    if missing {
                        "Файл службы отсутствует"
                    } else {
                        "Путь службы недоступен"
                    },
                    format!("Windows · {}", issue.message),
                    "Конфигурация SCM / файловая система",
                    if missing {
                        "Высокая"
                    } else {
                        "Ограниченная"
                    },
                    "Сверьте путь с установкой и политикой доступа.",
                ));
            }
            for name in conf.dependencies.iter().filter(|n| !n.starts_with('+')) {
                if !inv.rows.iter().any(|r| r.name.eq_ignore_ascii_case(name)) {
                    findings.push(finding(
                        "Зависимость отсутствует в доступном снимке",
                        name.clone(),
                        "SCM",
                        "Ограниченная",
                        "Обновите список и откройте дерево зависимостей.",
                    ));
                }
            }
        }
        if selected.state == 4 && selected.pid.is_none() && !selected.driver {
            findings.push(finding(
                "SCM сообщил Running без PID",
                String::new(),
                "QueryServiceStatusEx",
                "Ограниченная",
                "Повторите чтение и сверьте вкладку процесса.",
            ));
        }
        let elapsed = selected.observed_ms.saturating_sub(original.observed_ms);
        if matches!(selected.state, 2 | 3 | 5 | 6)
            && selected.wait_hint > 0
            && elapsed > u64::from(selected.wait_hint)
            && selected.state == original.state
            && selected.checkpoint == original.checkpoint
        {
            findings.push(finding(
                "Переход не продвинулся за время инвентаризации",
                format!(
                    "Контрольная точка {} · ожидание {} мс",
                    selected.checkpoint, selected.wait_hint
                ),
                "Два снимка SCM",
                "Ограниченная",
                "Повторите обновление и проверьте события SCM.",
            ));
        }
        Ok(Details {
            row: selected,
            config,
            findings,
        })
    })
    .await
}

#[derive(Serialize)]
pub(crate) struct Process {
    pid: u32,
    start_time: u64,
    name: String,
    cpu: Option<f32>,
    ram: Option<f64>,
    verified: bool,
    creation_filetime: Option<String>,
    path: String,
    shared: Vec<String>,
}
#[tauri::command]
pub(crate) async fn services_process(
    state: State<'_, Arc<Services>>,
    app: AppHandle,
    revision: String,
    name: String,
) -> Result<Option<Process>, Error> {
    let inv = state.get(&revision)?;
    let selected = row(&inv, &name)?;
    let before = aurora_core::background({
        let selected = selected.clone();
        move || scm::status(&scm::manager(false)?, &selected)
    })
    .await?;
    let Some(pid) = before.pid else {
        return Ok(None);
    };
    let identity = aurora_core::background(move || Ok(process_creation(pid).ok())).await?;
    let items = crate::get_process_list(app, None).await.map_err(|_| {
        error(
            "service_process",
            Category::DependencyUnavailable,
            "Process Explorer не вернул данные.",
        )
    })?;
    aurora_core::background(move || {
        let manager = scm::manager(true)?;
        let after = scm::status(&manager, &selected)?;
        if before.pid != after.pid || before.state != after.state {
            return Err(error(
                "service_pid_changed",
                Category::Conflict,
                "Состояние службы изменилось. Повторите выборку.",
            ));
        }
        let latest = process_creation(pid).ok();
        if identity
            .as_ref()
            .zip(latest.as_ref())
            .is_some_and(|(a, b)| a != b)
        {
            return Err(error(
                "service_pid_reused",
                Category::Conflict,
                "PID теперь относится к другому процессу.",
            ));
        }
        let item = items.into_iter().find(|r| r.pid == pid);
        let verified = identity
            .as_ref()
            .zip(latest.as_ref())
            .is_some_and(|(a, b)| a == b)
            && item
                .as_ref()
                .is_some_and(|r| r.creation_filetime == identity);
        let shared = inv
            .rows
            .iter()
            .filter(|r| r.name != selected.name && r.pid == Some(pid))
            .filter_map(|r| scm::status(&manager, r).ok())
            .filter(|r| r.pid == Some(pid))
            .map(|r| r.name)
            .collect();
        Ok(Some(Process {
            pid,
            start_time: item
                .as_ref()
                .filter(|_| verified)
                .map_or(0, |p| p.start_time),
            name: item
                .as_ref()
                .filter(|_| verified)
                .map_or_else(String::new, |p| p.name.clone()),
            cpu: item.as_ref().filter(|_| verified).and_then(|p| p.cpu_usage),
            ram: item.as_ref().filter(|_| verified).map(|p| p.memory_mb),
            path: item
                .filter(|_| verified)
                .map_or_else(String::new, |p| p.exe_path),
            shared,
            verified,
            creation_filetime: identity.filter(|_| verified),
        }))
    })
    .await
}

fn process_creation(pid: u32) -> Result<String, Error> {
    use crate::win_process_ffi::{
        OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, ScopedHandle, filetime_ticks,
        query_handle_creation,
    };
    let handle = ScopedHandle(unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) });
    if handle.0.is_null() {
        return Err(Error::io("services", &std::io::Error::last_os_error()));
    }
    query_handle_creation(handle.0)
        .map(|t| filetime_ticks(t).to_string())
        .map_err(|e| Error::io("services", &e))
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub(crate) enum Task {
    Tree,
    Events {
        days: u32,
        level: Option<u8>,
    },
    File {
        hash: bool,
    },
    Snapshot,
    Export {
        directory: PathBuf,
        format: ReportFormat,
        events: Option<(u32, Option<u8>)>,
    },
    Windows,
}
#[derive(Serialize)]
#[serde(tag = "type", content = "value", rename_all = "snake_case")]
pub(crate) enum ResultData {
    Tree(dependencies::Graph),
    Events(events::Page),
    File(Box<crate::storage_intelligence::file_details::Details>),
    Hash(String),
    Snapshot(snapshots::Summary),
    Export(PathBuf),
    Windows(bool),
}
#[tauri::command]
pub(crate) async fn services_task(
    app: AppHandle,
    core: State<'_, CoreState>,
    state: State<'_, Arc<Services>>,
    revision: String,
    name: Option<String>,
    task: Task,
) -> Result<ResultData, Error> {
    let inv = state.get(&revision)?;
    let selected = name.as_deref().map(|n| row(&inv, n)).transpose()?;
    let (kind, cancel) = match &task {
        Task::Tree => (Kind::ServicesTree, true),
        Task::Events { .. } => (Kind::ServicesEvents, true),
        Task::File { .. } => (Kind::ServicesFile, true),
        Task::Snapshot => (Kind::ServicesSnapshot, true),
        Task::Export { .. } => (Kind::ServicesExport, true),
        Task::Windows => (Kind::ServicesOpen, false),
    };
    aurora_core::run(app, Arc::clone(&core.0), kind, cancel, move |ticket| {
        let need = || selected.as_ref().ok_or_else(|| invalid("Выберите службу."));
        let (value, count, partial) = match task {
            Task::Tree => {
                let graph = dependencies::build(&inv.rows, need()?, ticket)?;
                let partial = graph.2;
                let count = graph.0.len() + graph.1.len();
                (ResultData::Tree(graph), count, partial)
            }
            Task::Events { days, level } => {
                let data = events::read(need()?, days, level, ticket)?;
                let count = data.records.len();
                let partial = data.partial;
                (ResultData::Events(data), count, partial)
            }
            Task::File { hash } => {
                let p = executable(need()?)?;
                let data = if hash {
                    ResultData::Hash(app_folder::hash(&p, ticket)?)
                } else {
                    ResultData::File(Box::new(app_folder::executable(&p)?))
                };
                (data, 1, false)
            }
            Task::Snapshot => (
                ResultData::Snapshot(snapshots::save(&inv, ticket)?),
                inv.rows.len(),
                false,
            ),
            Task::Export {
                directory,
                format,
                events: query,
            } => {
                if let Some((days, level)) = query {
                    let page = events::read(need()?, days, level, ticket)?;
                    let cells: Vec<_> = page
                        .records
                        .iter()
                        .map(|e| {
                            vec![
                                e.time.clone(),
                                e.id.to_string(),
                                e.level.to_string(),
                                e.description.into(),
                                e.correlation.into(),
                                e.state.clone().unwrap_or_default(),
                            ]
                        })
                        .collect();
                    let file = reports::export_details(
                        &directory,
                        "service-events",
                        ticket,
                        format,
                        &page,
                        &[
                            "Время UTC",
                            "ID",
                            "Уровень",
                            "Тип события",
                            "Связь",
                            "Состояние Windows",
                        ],
                        &cells,
                    )?;
                    (ResultData::Export(file), cells.len(), page.partial)
                } else {
                    let rows: Vec<_> = inv
                        .rows
                        .iter()
                        .filter(|r| selected.as_ref().is_none_or(|s| s.name == r.name))
                        .collect();
                    let cells: Vec<_> = rows
                        .iter()
                        .map(|r| {
                            vec![
                                r.name.clone(),
                                r.display.clone(),
                                r.state.to_string(),
                                r.start.map(|s| s.to_string()).unwrap_or_default(),
                                r.pid.map(|s| s.to_string()).unwrap_or_default(),
                                r.exit.to_string(),
                            ]
                        })
                        .collect();
                    let p = reports::export_details(
                        &directory,
                        "services",
                        ticket,
                        format,
                        &rows,
                        &[
                            "Имя SCM",
                            "Название",
                            "Состояние",
                            "Тип запуска",
                            "PID",
                            "Код Win32",
                        ],
                        &cells,
                    )?;
                    (ResultData::Export(p), rows.len(), inv.partial)
                }
            }
            Task::Windows => {
                let opened = open_windows()?;
                (ResultData::Windows(opened), 1, false)
            }
        };
        let summary = match value {
            ResultData::Windows(true) => "Открыта консоль служб Windows.",
            ResultData::Windows(false) => "Файл консоли служб показан в Проводнике.",
            _ => "Операция со сведениями SCM завершена.",
        };
        let mut done = Done::new(value, Outcome::counts(summary, count as u64, 0, None));
        if partial {
            done.warnings.push("Показан частичный результат.".into());
        }
        Ok(done)
    })
    .await
    .map_err(|e| e.error)
}
fn executable(row: &scm::Row) -> Result<PathBuf, Error> {
    let conf = scm::config(&scm::manager(false)?, &mut row.clone(), true)?;
    let path = conf
        .dll
        .or(conf.path)
        .ok_or_else(|| invalid("Безопасный путь к файлу не определён."))?;
    safe_path(&path)?;
    Ok(path)
}
fn open_windows() -> Result<bool, Error> {
    let mmc = crate::windows_host::system_path("mmc.exe").ok_or_else(lost)?;
    let console = mmc.parent().ok_or_else(lost)?.join("services.msc");
    match std::process::Command::new(mmc).arg(&console).spawn() {
        Ok(_) => Ok(true),
        Err(e) if e.raw_os_error() == Some(740) && console.is_file() => {
            crate::spawn_explorer_select(&crate::explorer_display_path(&console)).map_err(|_|
                error("service_console_location",Category::DependencyUnavailable,"Windows требует подтверждения для консоли. Не удалось открыть расположение."))?;
            Ok(false)
        }
        Err(e) => Err(Error::io("services", &e)),
    }
}
#[tauri::command]
pub(crate) async fn services_file_inspector(
    state: State<'_, Arc<Services>>,
    tools: State<'_, StorageTools>,
    revision: String,
    name: String,
) -> Result<file_commands::Picked, Error> {
    let selected = row(state.get(&revision)?.as_ref(), &name)?;
    let path = aurora_core::background(move || executable(&selected)).await?;
    file_commands::remember_pick(&tools, path)
}
#[tauri::command]
pub(crate) async fn services_snapshots() -> Result<Vec<snapshots::Summary>, Error> {
    aurora_core::background(snapshots::list).await
}
#[tauri::command]
pub(crate) async fn services_compare(from: String, to: String) -> Result<snapshots::Diff, Error> {
    aurora_core::background(move || snapshots::compare(&from, &to)).await
}
#[tauri::command]
pub(crate) async fn services_snapshot_delete(id: String) -> Result<(), Error> {
    aurora_core::background(move || snapshots::delete(&id)).await
}

#[derive(Serialize)]
pub(crate) struct Link {
    name: String,
    id: String,
    evidence: &'static str,
}
fn evidence(exe: &Path, file: Option<&Path>, root: Option<&Path>) -> Option<&'static str> {
    let norm = |p: &Path| {
        p.components()
            .map(|x| x.as_os_str().to_string_lossy().to_lowercase())
            .collect::<Vec<_>>()
    };
    let exe = norm(exe);
    if file.is_some_and(|p| norm(p) == exe) {
        return Some("Точное совпадение зарегистрированного файла");
    }
    let root = norm(root?);
    (root.len() > 2 && exe.len() > root.len() && exe.starts_with(&root))
        .then_some("Файл в каталоге приложения · возможная связь")
}
#[tauri::command]
pub(crate) async fn services_links(
    state: State<'_, Arc<Services>>,
    apps: State<'_, Arc<Apps>>,
    name: Option<String>,
    app_id: Option<String>,
) -> Result<Vec<Link>, Error> {
    let apps = apps.service_candidates();
    let inventory = state.inventory.lock().map_err(|_| lost())?.clone();
    aurora_core::background(move || {
        let manager = scm::manager(false)?;
        let mut links = Vec::new();
        if let Some(name) = name {
            let inv = inventory.ok_or_else(lost)?;
            let path = executable(&row(&inv, &name)?)?;
            for (id, name, file, root) in apps {
                if let Some(evidence) = evidence(&path, file.as_deref(), root.as_deref()) {
                    links.push(Link { name, id, evidence });
                }
            }
        } else if let Some(app_id) = app_id
            && let Some((_, _, file, root)) = apps.into_iter().find(|(id, ..)| id == &app_id)
        {
            if file.is_none() && root.is_none() {
                return Ok(links);
            }
            let inv =
                inventory.ok_or_else(|| invalid("Откройте «Службы», чтобы создать снимок SCM."))?;
            for row in inv.rows.iter().filter(|r| !r.driver) {
                let mut row = row.clone();
                if let Ok(c) = scm::config(&manager, &mut row, false)
                    && let Some(p) = c.path
                    && let Some(evidence) = evidence(&p, file.as_deref(), root.as_deref())
                    && safe_path(&p).is_ok()
                {
                    links.push(Link {
                        id: row.name.clone(),
                        name: row.display,
                        evidence,
                    });
                }
                if links.len() >= 64 {
                    break;
                }
            }
        }
        Ok(links)
    })
    .await
}
