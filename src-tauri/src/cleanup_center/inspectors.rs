use super::{cancelled, invalid, windows_components as components};
use crate::{
    app_manager::{AppComponent, AppComponentDetails, Apps},
    aurora_core::{
        self, CoreState,
        contracts::{Category, Error, Kind, Outcome},
        operations::Done,
    },
    services_manager::Services,
};
use serde::{Deserialize, Serialize};
use std::{sync::Arc, time::Instant};
use tauri::{AppHandle, State};
use windows::{
    Win32::UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL},
    core::{PCWSTR, w},
};

#[derive(Serialize)]
struct Component {
    id: String,
    name: String,
    version: Option<String>,
    publisher: Option<String>,
    package: Option<String>,
    scope: String,
    bytes: Option<u64>,
    class: &'static str,
    assessment: &'static str,
    basis: &'static str,
    reinstall: &'static str,
}
#[derive(Serialize)]
pub(crate) struct Inventory {
    applications: Vec<Component>,
    features: Option<Vec<components::Feature>>,
    provisioning_available: bool,
    elapsed_ms: u64,
    partial: bool,
}
fn classify(
    app: &AppComponent,
    provisioned: Option<bool>,
) -> (&'static str, &'static str, &'static str) {
    let entry = &app.entry;
    if entry.component.as_deref() == Some("Зависимость") {
        (
            "dependency",
            "Системная зависимость",
            "PackageManager определил пакет как framework.",
        )
    } else if entry.system || entry.management == "restricted" {
        (
            "protected",
            "Защищённый или ограниченный компонент",
            "Ограничение отмечено Windows PackageManager или параметрами регистрации NoRemove / SystemComponent.",
        )
    } else if provisioned == Some(true)
        && entry.publisher.as_deref().is_some_and(|p| {
            matches!(
                p,
                "Microsoft Corporation" | "Microsoft" | "Microsoft Windows"
            )
        })
    {
        (
            "provisioned",
            "Возможна потеря функциональности",
            "Пакет найден в провизии образа Windows и заявляет издателя Microsoft.",
        )
    } else if app.package_name.is_some() {
        (
            "packaged",
            "Доступность проверяет Windows",
            "Есть регистрация AppX / MSIX. Доступность удаления зависит от политики, пакетов и профиля.",
        )
    } else if entry.management == "registered" {
        (
            "desktop",
            "Зарегистрировано штатное удаление",
            "Установщик зарегистрировал удаление в Windows. Влияние на приложения зависит от их конфигурации.",
        )
    } else {
        (
            "unknown",
            "Недостаточно данных",
            "Источник не подтвердил доступность штатного удаления или назначение компонента.",
        )
    }
}
#[tauri::command]
pub(crate) async fn cleanup_inventory(
    app: AppHandle,
    core: State<'_, CoreState>,
    apps: State<'_, Arc<Apps>>,
) -> Result<Inventory, Error> {
    let (rows, partial) = apps.cleanup_inventory()?.rows();
    aurora_core::run(
        app,
        Arc::clone(&core.0),
        Kind::CleanupComponents,
        true,
        move |ticket| {
            let start = Instant::now();
            ticket.progress("Проверка провизии Windows", Some(15));
            let provisioned = components::provisioned(ticket)?;
            let mut applications = Vec::with_capacity(rows.len());
            for item in rows {
                cancelled(ticket)?;
                let is_provisioned = provisioned
                    .as_ref()
                    .zip(item.family.as_ref())
                    .map(|(keys, f)| keys.contains(&f.to_lowercase()));
                let (class, assessment, basis) = classify(&item, is_provisioned);
                let entry = item.entry;
                applications.push(Component {
                    id: entry.id,
                    name: entry.name,
                    publisher: entry.publisher,
                    version: entry.version,
                    package: entry.identifier,
                    scope: entry.scope,
                    bytes: entry.bytes,
                    class,
                    assessment,
                    basis,
                    reinstall: if class == "packaged" || class == "provisioned" {
                        "Возможность определяет каталог Windows и лицензия пакета."
                    } else {
                        "Источник не подтверждает возможность повторной установки."
                    },
                });
            }
            ticket.progress("Чтение дополнительных компонентов Windows", Some(65));
            let features = components::features(ticket)?;
            let is_partial = partial
                || features.as_ref().is_none_or(|result| result.partial)
                || provisioned.is_none();
            let features = features.map(|result| result.items);
            let count = applications.len() + features.as_ref().map_or(0, Vec::len);
            let result = Inventory {
                applications,
                features,
                provisioning_available: provisioned.is_some(),
                partial: is_partial,
                elapsed_ms: start.elapsed().as_millis() as u64,
            };
            let mut done = Done::new(
                result,
                Outcome::counts(
                    "Анализ компонентов Windows завершён.",
                    count as u64,
                    0,
                    None,
                ),
            );
            if is_partial {
                done.warnings
                    .push("Windows вернула неполный снимок компонентов.".into());
            }
            Ok(done)
        },
    )
    .await
    .map_err(|e| e.error)
}
#[tauri::command]
pub(crate) async fn cleanup_component(
    apps: State<'_, Arc<Apps>>,
    id: String,
) -> Result<Option<AppComponentDetails>, Error> {
    let (rows, _) = apps.cleanup_inventory()?.rows();
    let row = rows
        .into_iter()
        .find(|app| app.entry.id == id)
        .ok_or_else(|| invalid("Приложение отсутствует в снимке."))?;
    aurora_core::background(move || Ok(components::describe(&row))).await
}
#[derive(Serialize)]
struct LeftoverTimings {
    startup_ms: u64,
    scm_ms: u64,
    registered_paths_ms: u64,
}
#[derive(Serialize)]
pub(crate) struct Leftovers {
    inventory_revision: String,
    rows: Vec<Leftover>,
    stages: LeftoverTimings,
    partial: bool,
    elapsed_ms: u64,
}
#[derive(Serialize)]
pub(crate) struct Leftover {
    app_id: String,
    name: String,
    origin: String,
    target: String,
    status: &'static str,
    basis: String,
    confidence: &'static str,
    service: Option<String>,
    bytes: Option<u64>,
}
#[tauri::command]
pub(crate) async fn cleanup_leftovers(
    app: AppHandle,
    core: State<'_, CoreState>,
    apps: State<'_, Arc<Apps>>,
    services: State<'_, Arc<Services>>,
    plans: State<'_, Arc<super::Plans>>,
) -> Result<Leftovers, Error> {
    let plans = Arc::clone(plans.inner());
    let services = Arc::clone(services.inner());
    let apps = apps.cleanup_inventory()?;
    let (rows, missing) = apps.rows();
    aurora_core::run(
        app,
        Arc::clone(&core.0),
        Kind::CleanupLeftovers,
        true,
        move |ticket| {
            let start = Instant::now();
            ticket.progress("Чтение снимков приложений и SCM", Some(10));
            let startup = crate::collect_startup_items();
            cancelled(ticket)?;
            let startup_ms = start.elapsed().as_millis() as u64;
            let step = Instant::now();
            let (service_paths, service_partial) = services.cleanup_targets(ticket)?;
            let scm_ms = step.elapsed().as_millis() as u64;
            let step = Instant::now();
            let mut result = Leftovers {
                inventory_revision: apps.revision().into(),
                rows: vec![],
                stages: LeftoverTimings {
                    startup_ms,
                    scm_ms,
                    registered_paths_ms: 0,
                },
                partial: missing || service_partial,
                elapsed_ms: 0,
            };
            let total = rows.len().max(1);
            'apps: for (index, item) in rows.iter().enumerate() {
                cancelled(ticket)?;
                if index.is_multiple_of(15) {
                    ticket.progress(
                        "Проверка зарегистрированных путей",
                        Some(((index * 80 / total) + 15) as u8),
                    );
                }
                for signal in apps.cleanup_signals(&item.entry.id, &startup)? {
                    if matches!(signal.state, "missing" | "unavailable")
                        && let Some(target) = signal.target
                    {
                        result.rows.push(Leftover {
                            app_id: item.entry.id.clone(),
                            name: item.entry.name.clone(),
                            origin: signal.source,
                            target,
                            status: signal.state,
                            basis: signal.basis.into(),
                            confidence: if signal.state == "missing" {
                                "Подтверждено отсутствие объекта"
                            } else {
                                "Ограниченная · объект недоступен"
                            },
                            service: None,
                            bytes: None,
                        });
                    }
                    if result.rows.len() >= 1000 {
                        result.partial = true;
                        break 'apps;
                    }
                }
                for service in &service_paths {
                    if matches!(service.state, "missing" | "unavailable")
                        && let Some(basis) = apps.cleanup_association(&item.entry.id, &service.path)
                    {
                        result.rows.push(Leftover {
                            app_id: item.entry.id.clone(),
                            name: item.entry.name.clone(),
                            origin: "Windows SCM".into(),
                            target: service.path.display().to_string(),
                            status: service.state,
                            basis: basis.into(),
                            confidence: "Связь по зарегистрированному пути",
                            service: Some(service.name.clone()),
                            bytes: None,
                        });
                    }
                    if result.rows.len() >= 1000 {
                        result.partial = true;
                        break 'apps;
                    }
                }
            }
            result.stages.registered_paths_ms = step.elapsed().as_millis() as u64;
            result.elapsed_ms = start.elapsed().as_millis() as u64;
            let mut done = Done::new(
                result,
                Outcome::counts("Проверка возможных остатков завершена.", 0, 0, None),
            );
            done.result.processed = done.value.rows.len() as u64;
            if let Ok(mut cache) = plans.1.lock() {
                *cache = Some((
                    crate::aurora_core::contracts::now(),
                    done.value
                        .rows
                        .iter()
                        .filter(|row| row.status == "missing")
                        .count(),
                    done.value
                        .rows
                        .iter()
                        .filter(|row| row.status == "unavailable")
                        .count(),
                    done.value.partial,
                ));
            }
            if done.value.partial {
                done.warnings.push("Часть источников недоступна.".into());
            }
            Ok(done)
        },
    )
    .await
    .map_err(|e| e.error)
}
#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum SettingsPage {
    Apps,
    Optional,
    Storage,
}
#[tauri::command]
pub(crate) async fn cleanup_windows(
    app: AppHandle,
    core: State<'_, CoreState>,
    page: SettingsPage,
) -> Result<(), Error> {
    aurora_core::run(
        app,
        Arc::clone(&core.0),
        Kind::CleanupOpen,
        false,
        move |_| {
            let uri = match page {
                SettingsPage::Apps => w!("ms-settings:appsfeatures"),
                SettingsPage::Optional => w!("ms-settings:optionalfeatures"),
                SettingsPage::Storage => w!("ms-settings:storagesense"),
            };
            let ret = unsafe {
                ShellExecuteW(
                    None,
                    w!("open"),
                    uri,
                    PCWSTR::null(),
                    PCWSTR::null(),
                    SW_SHOWNORMAL,
                )
            };
            if ret.0 as isize <= 32 {
                return Err(Error::new(
                    "windows_settings",
                    Category::DependencyUnavailable,
                    "cleanup",
                    "Windows не открыла выбранную страницу параметров.",
                )
                .into());
            }
            Ok(Done::new(
                (),
                Outcome::counts("Открыты Параметры Windows.", 1, 0, None),
            ))
        },
    )
    .await
    .map_err(|e| e.error)
}
