use crate::{
    aurora_core::{
        self, CoreState,
        contracts::{Category, Error, Kind, Outcome},
        operations::Done,
        reports,
    },
    storage_intelligence::{StorageTools, app_folder},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, VecDeque},
    path::PathBuf,
    sync::{Arc, Mutex},
};
use tauri::{AppHandle, State};

#[cfg(windows)]
mod details;
mod inventory;
mod snapshots;
use inventory::{Collected, Inventory, Record};

#[derive(Default)]
pub(crate) struct Apps {
    current: Mutex<Option<Arc<Collected>>>,
    icons: Mutex<VecDeque<(String, Option<String>)>>,
}
fn error(code: &str, kind: Category, message: &str) -> Error {
    Error::new(code, kind, "apps", message)
}
fn invalid(message: &str) -> Error {
    Error::invalid("apps", message)
}
fn unavailable() -> Error {
    error(
        "apps_inventory_expired",
        Category::NotFound,
        "Обновите список приложений.",
    )
}

pub(crate) type ServiceCandidate = (String, String, Option<PathBuf>, Option<PathBuf>);

#[cfg(windows)]
pub(crate) use inventory::windows_sources::Runtime as PackageRuntime;

#[cfg(windows)]
pub(crate) struct AppComponent {
    pub entry: inventory::Entry,
    pub package_name: Option<String>,
    pub family: Option<String>,
}
#[cfg(windows)]
pub(crate) struct CleanupInventory(Arc<Collected>);

#[cfg(windows)]
impl CleanupInventory {
    pub fn revision(&self) -> &str {
        &self.0.view.revision
    }

    pub fn rows(&self) -> (Vec<AppComponent>, bool) {
        let current = &self.0;
        let rows = current
            .view
            .entries
            .iter()
            .filter_map(|entry| current.records.get(&entry.id))
            .map(|r| AppComponent {
                entry: r.entry.clone(),
                package_name: r.package_name.clone(),
                family: r.family.clone(),
            })
            .collect();
        (rows, current.view.partial())
    }
}
#[cfg(windows)]
#[derive(Serialize)]
pub(crate) struct AppComponentDetails {
    pub description: Option<String>,
    pub dependencies: Option<Vec<String>>,
}
#[cfg(windows)]
pub(crate) struct CleanupSignal {
    pub source: String,
    pub target: Option<String>,
    pub state: &'static str,
    pub basis: &'static str,
}
impl Apps {
    pub(crate) fn diagnostic_counts(&self) -> Option<(usize, usize, bool, u64)> {
        let cache = self.current.lock().ok()?;
        let view = &cache.as_ref()?.view;
        Some((
            view.entries.len(),
            view.skipped,
            view.partial(),
            view.observed_at,
        ))
    }

    #[cfg(windows)]
    pub(crate) fn cleanup_inventory(&self) -> Result<CleanupInventory, Error> {
        self.current
            .lock()
            .map_err(|_| unavailable())?
            .as_ref()
            .cloned()
            .map(CleanupInventory)
            .ok_or_else(unavailable)
    }
}

#[cfg(windows)]
impl CleanupInventory {
    #[cfg(windows)]
    pub(crate) fn cleanup_signals(
        &self,
        id: &str,
        startup: &[crate::StartupItem],
    ) -> Result<Vec<CleanupSignal>, Error> {
        let r = self.0.records.get(id).ok_or_else(unavailable)?;
        let mut signals: Vec<_> = details::signals(r)
            .into_iter()
            .map(|s| CleanupSignal {
                source: s.source,
                target: s.target,
                state: s.state,
                basis: s.basis,
            })
            .collect();
        signals.extend(
            details::startup(r, startup)
                .into_iter()
                .filter(|s| s.target_path.is_some())
                .map(|s| CleanupSignal {
                    source: format!("Автозагрузка · {}", s.location),
                    target: s.target_path,
                    state: s.target_status,
                    basis: s.evidence,
                }),
        );
        Ok(signals)
    }
    #[cfg(windows)]
    pub(crate) fn cleanup_association(
        &self,
        id: &str,
        target: &std::path::Path,
    ) -> Option<&'static str> {
        let row = self.0.records.get(id)?;
        if row
            .executable
            .as_deref()
            .is_some_and(|exe| exe.as_os_str().eq_ignore_ascii_case(target.as_os_str()))
        {
            return Some("Точное совпадение зарегистрированного файла.");
        }
        let path = row
            .entry
            .location
            .as_deref()
            .and_then(inventory::local_path)?;
        (!details::is_broad(&path) && inventory::under(target, &path))
            .then_some("Цель SCM внутри зарегистрированного каталога · возможная связь.")
    }
}

impl Apps {
    pub(crate) fn service_candidates(&self) -> Vec<ServiceCandidate> {
        let Ok(cache) = self.current.lock() else {
            return Vec::new();
        };
        let Some(cache) = cache.as_ref() else {
            return Vec::new();
        };
        cache
            .records
            .values()
            .map(|row| {
                (
                    row.entry.id.clone(),
                    row.entry.name.clone(),
                    row.executable.clone(),
                    row.entry
                        .location
                        .as_deref()
                        .and_then(inventory::local_path),
                )
            })
            .collect()
    }

    fn inventory(&self, revision: &str) -> Result<Arc<Collected>, Error> {
        self.current
            .lock()
            .map_err(|_| unavailable())?
            .as_ref()
            .filter(|state| state.view.revision == revision)
            .cloned()
            .ok_or_else(unavailable)
    }
    fn record(&self, revision: &str, id: &str) -> Result<Record, Error> {
        inventory::validate_id(id)?;
        self.inventory(revision)?
            .records
            .get(id)
            .cloned()
            .ok_or_else(unavailable)
    }
}

#[tauri::command]
pub(crate) async fn apps_inventory(
    app: AppHandle,
    core: State<'_, CoreState>,
    state: State<'_, Arc<Apps>>,
) -> Result<inventory::Inventory, Error> {
    let apps = Arc::clone(state.inner());
    aurora_core::run(
        app,
        Arc::clone(&core.0),
        Kind::AppsInventory,
        true,
        move |ticket| {
            let result = inventory::collect(ticket)?;
            ticket.freeze("Публикация списка приложений")?;
            let view = result.view.clone();
            *apps.current.lock().map_err(|_| unavailable())? = Some(Arc::new(result));
            let mut notes = view.warnings.clone();
            if view.skipped > 0 {
                notes.push("Часть записей не содержала доступных сведений.".into());
            }
            Ok(Done {
                result: Outcome::counts(
                    "Инвентаризация приложений завершена.",
                    view.entries.len() as u64,
                    view.skipped as u64,
                    None,
                ),
                value: view,
                warnings: notes,
            })
        },
    )
    .await
    .map_err(|failure| failure.error)
}

#[tauri::command]
pub(crate) fn apps_cached(state: State<'_, Arc<Apps>>) -> Result<Option<Inventory>, Error> {
    Ok(state
        .current
        .lock()
        .map_err(|_| unavailable())?
        .as_ref()
        .map(|current| current.view.clone()))
}

#[tauri::command]
pub(crate) async fn apps_icons(
    state: State<'_, Arc<Apps>>,
    revision: String,
    ids: Vec<String>,
) -> Result<HashMap<String, Option<String>>, Error> {
    if ids.len() > 24 {
        return Err(invalid("Запрос иконок ограничен 24 приложениями."));
    }
    let current = state.inventory(&revision)?;
    let state = Arc::clone(state.inner());
    aurora_core::background(move || {
        let mut result = HashMap::new();
        for id in ids {
            let Some(row) = current.records.get(&id) else {
                continue;
            };
            let key = format!("{revision}:{id}");
            let cached = state
                .icons
                .lock()
                .map_err(|_| unavailable())?
                .iter()
                .find(|(k, _)| *k == key)
                .map(|(_, v)| v.clone());
            let icon = match cached {
                Some(icon) => icon,
                None => {
                    #[cfg(windows)]
                    let value = details::icon(row);
                    #[cfg(not(windows))]
                    let value = None;
                    let mut icons = state.icons.lock().map_err(|_| unavailable())?;
                    icons.push_front((key, value.clone()));
                    icons.truncate(256);
                    value
                }
            };
            result.insert(id, icon);
        }
        Ok(result)
    })
    .await
}

#[derive(Serialize)]
pub(crate) struct AppDetails {
    #[cfg(windows)]
    signals: Vec<details::Signal>,
    executable: Option<PathBuf>,
    inspectable: bool,
}
#[cfg(windows)]
#[tauri::command]
pub(crate) async fn apps_details(
    state: State<'_, Arc<Apps>>,
    revision: String,
    id: String,
) -> Result<AppDetails, Error> {
    let row = state.record(&revision, &id)?;
    aurora_core::background(move || {
        let executable = details::exe(&row);
        let inspectable = executable
            .as_deref()
            .is_some_and(|path| details::safe_file(path).is_ok());
        Ok(AppDetails {
            signals: details::signals(&row),
            executable,
            inspectable,
        })
    })
    .await
}

#[cfg(windows)]
#[tauri::command]
pub(crate) async fn apps_activity(
    state: State<'_, Arc<Apps>>,
    app: AppHandle,
    revision: String,
    id: String,
) -> Result<Vec<details::Process>, Error> {
    let entry = state.record(&revision, &id)?;
    let items = crate::get_process_list(app, None).await.map_err(|_| {
        error(
            "apps_processes",
            Category::DependencyUnavailable,
            "Список процессов недоступен.",
        )
    })?;
    aurora_core::background(move || Ok(details::processes(&entry, items))).await
}

#[cfg(windows)]
#[tauri::command]
pub(crate) async fn apps_startup(
    state: State<'_, Arc<Apps>>,
    revision: String,
    id: String,
) -> Result<Vec<details::Startup>, Error> {
    let entry = state.record(&revision, &id)?;
    aurora_core::background(move || Ok(details::startup(&entry, &crate::collect_startup_items())))
        .await
}

#[derive(Serialize)]
pub(crate) struct SizeResult {
    footprint: app_folder::Footprint,
    shared: bool,
}
#[cfg(windows)]
#[tauri::command]
pub(crate) async fn apps_size(
    app: AppHandle,
    core: State<'_, CoreState>,
    state: State<'_, Arc<Apps>>,
    revision: String,
    id: String,
) -> Result<SizeResult, Error> {
    let current = state.inventory(&revision)?;
    let row = state.record(&revision, &id)?;
    aurora_core::run(
        app,
        Arc::clone(&core.0),
        Kind::AppsStorage,
        true,
        move |ticket| {
            let (path, shared) = details::scan_root(&row, current.records.values())?;
            let footprint = app_folder::measure(&path, ticket)?;
            let partial = footprint.partial();
            let counts = Outcome::counts(
                "Измерение каталога завершено.",
                footprint.files,
                footprint.skipped + footprint.skipped_links,
                Some(footprint.logical),
            );
            let warnings = if partial || shared {
                vec![
                    "Покрытие ограничено или каталог используется несколькими приложениями.".into(),
                ]
            } else {
                Vec::new()
            };
            Ok(Done {
                value: SizeResult { footprint, shared },
                result: counts,
                warnings,
            })
        },
    )
    .await
    .map_err(|failure| failure.error)
}

#[derive(Serialize)]
pub(crate) struct SecurityResult {
    details: Option<crate::storage_intelligence::file_details::Details>,
    sha256: Option<String>,
}
#[cfg(windows)]
#[tauri::command]
pub(crate) async fn apps_security(
    app: AppHandle,
    core: State<'_, CoreState>,
    state: State<'_, Arc<Apps>>,
    revision: String,
    id: String,
    hash: bool,
) -> Result<SecurityResult, Error> {
    let entry = state.record(&revision, &id)?;
    aurora_core::run(
        app,
        Arc::clone(&core.0),
        Kind::AppsSecurity,
        true,
        move |ticket| {
            let exe = details::exe(&entry)
                .ok_or_else(|| invalid("Не удалось однозначно определить исполняемый файл."))?;
            details::safe_file(&exe)?;
            inventory::cancelled(ticket)?;
            ticket.progress(
                if hash {
                    "Чтение SHA-256"
                } else {
                    "Проверка подписи Windows"
                },
                None,
            );
            let result = if hash {
                SecurityResult {
                    details: None,
                    sha256: Some(app_folder::hash(&exe, ticket)?),
                }
            } else {
                SecurityResult {
                    details: Some(app_folder::executable(&exe)?),
                    sha256: None,
                }
            };
            inventory::cancelled(ticket)?;
            Ok(Done::new(
                result,
                Outcome::counts("Проверка исполняемого файла завершена.", 1, 0, None),
            ))
        },
    )
    .await
    .map_err(|failure| failure.error)
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Action {
    Folder,
    Properties,
    Windows,
    Uninstall,
    Inspector,
}
#[cfg(windows)]
#[tauri::command]
pub(crate) async fn apps_open(
    app: AppHandle,
    core: State<'_, CoreState>,
    state: State<'_, Arc<Apps>>,
    tools: State<'_, StorageTools>,
    revision: String,
    id: String,
    action: Action,
) -> Result<Option<crate::storage_intelligence::file_commands::Picked>, Error> {
    use crate::storage_intelligence::file_commands::remember_pick;
    let entry = state.record(&revision, &id)?;
    if matches!(action, Action::Inspector) {
        let path = aurora_core::background(move || {
            let exe =
                details::exe(&entry).ok_or_else(|| invalid("Исполняемый файл не определён."))?;
            details::safe_file(&exe)?;
            Ok(exe)
        })
        .await?;
        return remember_pick(&tools, path).map(Some);
    }
    aurora_core::run(app, Arc::clone(&core.0), Kind::AppsOpen, false, move |_| {
        open(&entry, action)?;
        Ok(Done::new(
            None,
            Outcome::counts("Открыт штатный интерфейс Windows.", 1, 0, None),
        ))
    })
    .await
    .map_err(|failure| failure.error)
}

#[cfg(windows)]
fn open(row: &Record, action: Action) -> Result<(), Error> {
    use std::os::windows::ffi::OsStrExt;
    use windows::{
        Win32::UI::{
            Shell::{SHOP_FILEPATH, SHObjectProperties, ShellExecuteW},
            WindowsAndMessaging::SW_SHOWNORMAL,
        },
        core::{PCWSTR, w},
    };
    let failure = || {
        error(
            "apps_shell",
            Category::DependencyUnavailable,
            "Windows не удалось открыть выбранный интерфейс.",
        )
    };
    match action {
        Action::Folder => {
            let path = details::safe_root(row)?;
            let _pin = crate::cleanup_fs::pin_directories(&path, true)
                .map_err(|e| Error::io("apps", &e))?;
            crate::spawn_explorer_folder(&crate::explorer_display_path(&path))
                .map_err(|_| failure())
        }
        Action::Properties => {
            let path = if let Some(exe) = details::exe(row) {
                details::safe_file(&exe)?;
                exe
            } else {
                details::safe_root(row)?
            };
            let target: Vec<_> = path.as_os_str().encode_wide().chain([0]).collect();
            let ok = unsafe {
                SHObjectProperties(None, SHOP_FILEPATH, PCWSTR(target.as_ptr()), PCWSTR::null())
            };
            ok.ok().map_err(|_| failure())
        }
        Action::Windows | Action::Uninstall => {
            if matches!(action, Action::Uninstall) && row.entry.management == "restricted" {
                return Err(invalid(
                    "Этот компонент имеет системные ограничения. Доступные действия определяет Windows.",
                ));
            }
            // Windows accepts a package family for the App features page. Only the trusted source's valid PFN is used.
            let specific = row.family.as_deref().filter(|name| {
                name.len() <= 128
                    && !name.is_empty()
                    && name
                        .bytes()
                        .all(|ch| ch.is_ascii_alphanumeric() || b"._-".contains(&ch))
            });
            let uri = match (action, specific) {
                (Action::Windows, Some(package)) if row.entry.management != "restricted" => {
                    format!("ms-settings:appsfeatures-app?{package}")
                }
                _ => "ms-settings:appsfeatures".into(),
            };
            let target: Vec<_> = uri.encode_utf16().chain([0]).collect();
            let opened = unsafe {
                ShellExecuteW(
                    None,
                    w!("open"),
                    PCWSTR(target.as_ptr()),
                    PCWSTR::null(),
                    PCWSTR::null(),
                    SW_SHOWNORMAL,
                )
            };
            if opened.0 as isize > 32 {
                Ok(())
            } else {
                Err(failure())
            }
        }
        Action::Inspector => Err(invalid("Неверное действие для интерфейса Windows.")),
    }
}

#[tauri::command]
pub(crate) async fn apps_snapshot_list() -> Result<Vec<snapshots::Summary>, Error> {
    aurora_core::background(snapshots::list).await
}
#[tauri::command]
pub(crate) async fn apps_snapshot_save(
    app: AppHandle,
    core: State<'_, CoreState>,
    state: State<'_, Arc<Apps>>,
    revision: String,
) -> Result<snapshots::Summary, Error> {
    let current = state.inventory(&revision)?;
    aurora_core::run(
        app,
        Arc::clone(&core.0),
        Kind::AppsSnapshot,
        true,
        move |ticket| {
            let result = snapshots::create(&current.view, ticket)?;
            Ok(Done::new(
                result,
                Outcome::counts(
                    "Снимок инвентаризации сохранён.",
                    current.view.entries.len() as u64,
                    0,
                    None,
                ),
            ))
        },
    )
    .await
    .map_err(|failure| failure.error)
}
#[tauri::command]
pub(crate) async fn apps_snapshot_delete(id: String) -> Result<(), Error> {
    aurora_core::background(move || snapshots::delete(&id)).await
}
#[tauri::command]
pub(crate) async fn apps_snapshot_compare(
    first: String,
    second: String,
) -> Result<snapshots::Comparison, Error> {
    aurora_core::background(move || snapshots::compare(&first, &second)).await
}

#[tauri::command]
pub(crate) async fn apps_export(
    app: AppHandle,
    core: State<'_, CoreState>,
    state: State<'_, Arc<Apps>>,
    revision: String,
    id: Option<String>,
    directory: PathBuf,
    format: crate::aurora_core::contracts::ReportFormat,
) -> Result<PathBuf, Error> {
    let current = state.inventory(&revision)?;
    if let Some(id) = &id {
        state.record(&revision, id)?;
    }
    aurora_core::run(
        app,
        Arc::clone(&core.0),
        Kind::AppsExport,
        true,
        move |ticket| {
            let entries: Vec<_> = current
                .view
                .entries
                .iter()
                .filter(|row| id.as_ref().is_none_or(|id| id == &row.id))
                .collect();
            let mut cells = Vec::with_capacity(entries.len());
            for row in &entries {
                inventory::cancelled(ticket)?;
                cells.push(vec![
                    row.name.clone(),
                    row.publisher.clone().unwrap_or_default(),
                    row.version.clone().unwrap_or_default(),
                    row.kind.label().into(),
                    row.architecture.clone().unwrap_or_default(),
                    row.date
                        .clone()
                        .or_else(|| row.installed_ms.map(|v| v.to_string()))
                        .unwrap_or_default(),
                    row.bytes.map(|v| v.to_string()).unwrap_or_default(),
                    row.location.clone().unwrap_or_default(),
                    row.scope.clone(),
                    row.identifier.clone().unwrap_or_default(),
                    row.source.clone(),
                    row.component.clone().unwrap_or_default(),
                    row.management.clone(),
                ]);
            }
            let path = reports::export_details(
                &directory,
                "apps",
                ticket,
                format,
                &entries,
                &[
                    "Имя",
                    "Издатель",
                    "Версия",
                    "Тип",
                    "Архитектура",
                    "Дата реестра или Unix мс",
                    "Зарегистрировано, Б",
                    "Каталог",
                    "Область",
                    "Идентификатор",
                    "Источник",
                    "Компонент",
                    "Доступность управления",
                ],
                &cells,
            )?;
            Ok(Done::new(
                path,
                Outcome::counts("Отчёт приложений сохранён.", entries.len() as u64, 0, None),
            ))
        },
    )
    .await
    .map_err(|failure| failure.error)
}

#[cfg(windows)]
#[test]
fn cleanup_keeps_captured_inventory_after_refresh() {
    let apps = Apps::default();
    let inventory = |revision: &str, location: &str| {
        let entry: inventory::Entry = serde_json::from_value(serde_json::json!({
            "id": "demo", "name": "Demo", "kind": "win32", "location": location,
            "scope": "test", "source": "fixture", "system": false, "management": "registered"
        }))
        .unwrap();
        Arc::new(Collected {
            view: Inventory {
                revision: revision.into(),
                observed_at: 42,
                entries: vec![entry.clone()],
                warnings: vec![],
                skipped: 0,
                elapsed_ms: 0,
            },
            records: HashMap::from([(
                "demo".into(),
                Record {
                    entry,
                    executable: None,
                    logo: None,
                    family: None,
                    package_name: None,
                },
            )]),
        })
    };
    *apps.current.lock().unwrap() = Some(inventory("a", r"C:/Fixture/first"));
    let before = apps.cleanup_inventory().unwrap();
    *apps.current.lock().unwrap() = Some(inventory("b", r"C:/Fixture/second"));
    let target = std::path::Path::new(r"C:/Fixture/first/service.exe");
    assert_eq!(before.revision(), "a");
    assert!(before.cleanup_association("demo", target).is_some());
    assert!(
        apps.cleanup_inventory()
            .unwrap()
            .cleanup_association("demo", target)
            .is_none()
    );
}
