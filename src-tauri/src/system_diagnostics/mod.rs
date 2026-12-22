mod adapters;
mod check_registry;
mod contracts;
mod drivers;
pub(crate) mod engine;
mod events;
mod graphics;
mod inventory;
mod native;
mod providers;
mod rules;
mod security;
mod sensors;
mod smbios;
mod snapshots;
mod storage_health;
#[cfg(test)]
mod tests;

use self::contracts::{Availability, Device, Finding, Severity, Timing};
use crate::{
    AppState,
    aurora_core::{
        self, CoreState,
        contracts::{Category, Error, Kind, Outcome, ReportFormat, now},
        operations::{Done, Ticket},
        reports,
    },
};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};
use tauri::{AppHandle, Manager, State};

const SOURCE: &str = "diagnostics";
const SCHEMA: u32 = 1;

#[derive(Clone, Copy, Debug, Deserialize, Serialize, Eq, Hash, PartialEq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Area {
    Overview,
    Firmware,
    Cpu,
    Memory,
    Graphics,
    Storage,
    Security,
    Drivers,
    Sensors,
}

impl Area {
    const ALL: [Self; 9] = [
        Self::Overview,
        Self::Firmware,
        Self::Cpu,
        Self::Memory,
        Self::Graphics,
        Self::Storage,
        Self::Security,
        Self::Drivers,
        Self::Sensors,
    ];

    fn title(self) -> &'static str {
        match self {
            Self::Overview => "Обзор",
            Self::Firmware => "BIOS и UEFI",
            Self::Cpu => "Процессор",
            Self::Memory => "Память",
            Self::Graphics => "Графика и PCIe",
            Self::Storage => "Состояние накопителей",
            Self::Security => "Защита Windows",
            Self::Drivers => "Драйверы",
            Self::Sensors => "Датчики",
        }
    }

    fn needs_base(self) -> bool {
        !matches!(self, Self::Drivers | Self::Sensors)
    }
}

#[derive(Serialize)]
pub(crate) struct Section {
    schema: u32,
    area: Area,
    at: u64,
    inventory_at: Option<u64>,
    partial: bool,
    devices: Vec<Device>,
    findings: Vec<Finding>,
    timings: Vec<Timing>,
    elapsed_ms: u64,
}

impl Section {
    fn new(area: Area, devices: Vec<Device>, partial: bool) -> Self {
        Self {
            schema: SCHEMA,
            area,
            at: now(),
            inventory_at: None,
            partial,
            devices,
            findings: Vec::new(),
            timings: Vec::new(),
            elapsed_ms: 0,
        }
    }
}

#[derive(Default)]
pub(crate) struct Diagnostics(Mutex<Cache>);

#[derive(Default)]
struct Cache {
    inventory: Option<Arc<inventory::Base>>,
    sections: HashMap<Area, Arc<Section>>,
    drivers: Option<drivers::Inventory>,
}

impl Diagnostics {
    fn lock(&self) -> Result<MutexGuard<'_, Cache>, Error> {
        self.0.lock().map_err(|_| {
            Error::new(
                "diagnostics_cache",
                Category::InternalError,
                SOURCE,
                "Хранилище результатов диагностики недоступно.",
            )
        })
    }
}

#[derive(Default, Serialize)]
pub(crate) struct Summary {
    sections: usize,
    confirmed: usize,
    attention: usize,
}

#[derive(Serialize)]
pub(crate) struct Cached {
    section: Option<Arc<Section>>,
    summary: Summary,
    section_bytes: usize,
}

#[tauri::command]
pub(crate) fn system_diagnostics_cached(
    state: State<'_, Arc<Diagnostics>>,
    area: Area,
) -> Result<Cached, Error> {
    let cache = state.lock()?;
    let section = cache.sections.get(&area).cloned();
    let mut summary = Summary {
        sections: cache.sections.len(),
        ..Summary::default()
    };
    for finding in cache.sections.values().flat_map(|entry| &entry.findings) {
        match finding.status {
            Severity::Healthy | Severity::Information => summary.confirmed += 1,
            Severity::Warning | Severity::Critical => {
                summary.confirmed += 1;
                summary.attention += 1;
            }
            _ => (),
        }
    }
    drop(cache);
    let section_bytes = section
        .as_ref()
        .and_then(|s| serde_json::to_vec(s).ok())
        .map_or(0, |data| data.len());
    Ok(Cached {
        section,
        summary,
        section_bytes,
    })
}

#[tauri::command]
pub(crate) async fn system_diagnostics_scan(
    app: AppHandle,
    state: State<'_, Arc<Diagnostics>>,
    core: State<'_, CoreState>,
    area: Option<Area>,
    refresh: bool,
) -> Result<(), Error> {
    let cache = Arc::clone(&state);
    let owner = app.clone();
    aurora_core::run(
        app,
        core.0.clone(),
        Kind::SystemDiagnostics,
        true,
        move |ticket| {
            let app_state = owner.state::<AppState>();
            let areas = area
                .as_ref()
                .map_or(Area::ALL.as_slice(), std::slice::from_ref);
            let mut collected = 0;
            let mut incomplete = 0;
            let mut base = cache.lock()?.inventory.clone();
            if (refresh || base.is_none()) && areas.iter().any(|area| area.needs_base()) {
                ticket.progress("Инвентаризация платформы", Some(0));
                let next = Arc::new(inventory::Base::load(ticket)?);
                if ticket.cancelled() {
                    return Err(Error::cancelled(SOURCE).into());
                }
                cache.lock()?.inventory = Some(next.clone());
                base = Some(next);
            }
            for (index, &area) in areas.iter().enumerate() {
                if ticket.cancelled() {
                    return Err(Error::cancelled(SOURCE).into());
                }
                if !refresh && cache.lock()?.sections.contains_key(&area) {
                    continue;
                }
                ticket.progress(area.title(), Some(((100 * index) / areas.len()) as u8));
                let started = Instant::now();
                let mut driver_rows = None;
                let mut result = match area {
                    Area::Drivers => {
                        let (section, rows) = drivers::collect(ticket)?;
                        driver_rows = Some(rows);
                        section
                    }
                    Area::Sensors => sensors::collect(&app_state),
                    _ => {
                        let base = base.as_ref().ok_or_else(|| {
                            Error::new(
                                "inventory_missing",
                                Category::InternalError,
                                SOURCE,
                                "Инвентаризация платформы недоступна.",
                            )
                        })?;
                        match area {
                            Area::Overview => base.overview(&app_state),
                            Area::Firmware => base.firmware(security::secure(
                                base.boot,
                                None,
                                Availability::Unknown,
                            )),
                            Area::Cpu => sensors::cpu(base, &app_state),
                            Area::Memory => base.memory(&app_state),
                            Area::Graphics => graphics::collect(base, &app_state, ticket)?,
                            Area::Storage => storage_health::collect(base, ticket)?,
                            Area::Security => security::collect(base, ticket)?,
                            Area::Drivers | Area::Sensors => unreachable!(),
                        }
                    }
                };
                result.inventory_at = base.as_ref().filter(|_| area.needs_base()).map(|b| b.at);
                result.elapsed_ms = started.elapsed().as_millis() as u64;
                if result.partial {
                    incomplete += 1;
                    result.findings.push(Finding {
                        title: "Некоторые источники недоступны".into(),
                        category: area.title(),
                        status: Severity::Unavailable,
                        source: "AURORA · состояние источников",
                        evidence: "Проверка вернула частичный снимок.".into(),
                        explanation: "Доступные данные сохранены.",
                        confidence: "Высокая для состояния запроса",
                        limitations: "Причины доступны рядом с показателями и в списке источников.",
                        recommendation: "При необходимости повторите проверку выбранного раздела.",
                    });
                }
                if ticket.cancelled() {
                    return Err(Error::cancelled(SOURCE).into());
                }
                let mut cache = cache.lock()?;
                if let Some(rows) = driver_rows {
                    cache.drivers = Some(rows);
                }
                cache.sections.insert(area, Arc::new(result));
                collected += 1;
            }
            ticket.freeze("Проверка завершена")?;
            let mut result = Done::new(
                (),
                Outcome::counts(
                    "Проверка аппаратной конфигурации завершена.",
                    collected,
                    incomplete,
                    None,
                ),
            );
            if incomplete > 0 {
                result
                    .warnings
                    .push("Часть источников не вернула данные.".into());
            }
            Ok(result)
        },
    )
    .await
    .map_err(|failure| failure.error)
}

#[tauri::command]
pub(crate) fn system_diagnostics_drivers(
    state: State<'_, Arc<Diagnostics>>,
    page: usize,
    category: Option<String>,
    query: String,
) -> Result<Option<drivers::Page>, Error> {
    if query.len() > 384
        || category.as_ref().is_some_and(|s| {
            ![
                "gpu",
                "chipset",
                "network",
                "storage",
                "audio",
                "usb",
                "bluetooth",
                "other",
            ]
            .contains(&s.as_str())
        })
    {
        return Err(Error::invalid(
            SOURCE,
            "Проверьте параметры фильтра устройств.",
        ));
    }
    let cache = state.lock()?;
    Ok(cache
        .drivers
        .as_ref()
        .map(|data| data.page(page, category.as_deref(), &query)))
}

#[tauri::command]
pub(crate) async fn system_diagnostics_driver_ids(
    app: AppHandle,
    state: State<'_, Arc<Diagnostics>>,
    core: State<'_, CoreState>,
    revision: String,
    index: usize,
) -> Result<Device, Error> {
    let cache = Arc::clone(&state);
    aurora_core::run(
        app,
        core.0.clone(),
        Kind::HardwareIds,
        true,
        move |ticket| {
            let id = cache
                .lock()?
                .drivers
                .as_ref()
                .and_then(|rows| rows.id(&revision, index))
                .map(str::to_owned)
                .ok_or_else(|| {
                    Error::invalid(
                        SOURCE,
                        "Инвентаризация изменилась. Повторите запрос для выбранного устройства.",
                    )
                })?;
            ticket.progress("Чтение Hardware ID устройства", None);
            let device = drivers::read_ids(&id, ticket)?;
            let found = device.metrics.iter().filter(|m| m.value.is_some()).count() as u64;
            let mut result = Done::new(
                device,
                Outcome::counts(
                    "Запрос Hardware ID завершён.",
                    found,
                    u64::from(found == 0),
                    None,
                ),
            );
            if found == 0 {
                result
                    .warnings
                    .push("Hardware ID устройства недоступен.".into());
            }
            Ok(result)
        },
    )
    .await
    .map_err(|failure| failure.error)
}

#[tauri::command]
pub(crate) async fn system_diagnostics_device_manager() -> Result<(), Error> {
    aurora_core::background(|| {
        #[cfg(windows)]
        if let (Some(mmc), Some(console)) = (
            crate::windows_host::system_path("mmc"),
            crate::windows_host::system_path("devmgmt.msc"),
        ) {
            return std::process::Command::new(mmc)
                .arg(console)
                .spawn()
                .map(|_| ())
                .map_err(|err| {
                    let mut error = Error::new(
                        "device_manager",
                        Category::DependencyUnavailable,
                        SOURCE,
                        "Не удалось открыть Диспетчер устройств.",
                    );
                    error.os_code = err.raw_os_error();
                    error
                });
        }
        Err(Error::new(
            "device_manager",
            Category::DependencyUnavailable,
            SOURCE,
            "Диспетчер устройств недоступен.",
        ))
    })
    .await
}

#[derive(Serialize)]
struct Report {
    schema: u32,
    exported_at: u64,
    checked_sections: Vec<Arc<Section>>,
    unchecked_sections: Vec<Area>,
}

impl Report {
    fn from_cache(cache: &Cache) -> Self {
        let mut checked_sections = Vec::new();
        let mut unchecked_sections = Vec::new();
        for area in Area::ALL {
            if let Some(section) = cache.sections.get(&area) {
                let devices = section
                    .devices
                    .iter()
                    .map(|device| {
                        Device::new(
                            device.title.clone(),
                            device
                                .metrics
                                .iter()
                                .filter(|metric| !metric.local_only)
                                .cloned()
                                .collect(),
                        )
                    })
                    .collect();
                checked_sections.push(Arc::new(Section {
                    devices,
                    area,
                    schema: SCHEMA,
                    at: section.at,
                    inventory_at: section.inventory_at,
                    partial: section.partial,
                    findings: section.findings.clone(),
                    timings: section.timings.clone(),
                    elapsed_ms: section.elapsed_ms,
                }));
            } else {
                unchecked_sections.push(area);
            }
        }
        Self {
            schema: SCHEMA,
            exported_at: now(),
            checked_sections,
            unchecked_sections,
        }
    }

    fn rows(&self) -> Vec<Vec<String>> {
        let mut rows = Vec::new();
        for section in &self.checked_sections {
            for device in &section.devices {
                for metric in &device.metrics {
                    rows.push(vec![
                        section.area.title().into(),
                        device.title.clone(),
                        metric.label.clone(),
                        metric.value.clone().unwrap_or_else(|| "Н/Д".into()),
                        metric.unit.unwrap_or_default().into(),
                        metric.status.label().into(),
                        metric.source.into(),
                        metric.reason.clone().unwrap_or_default(),
                        metric.measured_at.unwrap_or(section.at).to_string(),
                    ]);
                }
            }
            for finding in &section.findings {
                rows.push(vec![
                    section.area.title().into(),
                    finding.category.into(),
                    finding.title.clone(),
                    finding.evidence.clone(),
                    String::new(),
                    finding.status.label().into(),
                    finding.source.into(),
                    format!(
                        "{} Достоверность: {}. {} {}",
                        finding.explanation,
                        finding.confidence,
                        finding.limitations,
                        finding.recommendation
                    ),
                    section.at.to_string(),
                ]);
            }
        }
        for area in &self.unchecked_sections {
            rows.push(vec![
                area.title().into(),
                String::new(),
                "Раздел".into(),
                "Н/Д".into(),
                String::new(),
                Severity::NotTested.label().into(),
                String::new(),
                String::new(),
                String::new(),
            ]);
        }
        rows
    }
}

#[tauri::command]
pub(crate) async fn system_diagnostics_export(
    app: AppHandle,
    state: State<'_, Arc<Diagnostics>>,
    core: State<'_, CoreState>,
    directory: PathBuf,
    format: ReportFormat,
) -> Result<PathBuf, Error> {
    let cache = Arc::clone(&state);
    aurora_core::run(
        app,
        core.0.clone(),
        Kind::HardwareReport,
        true,
        move |ticket| {
            ticket.progress("Подготовка аппаратного отчёта", None);
            let report = {
                let cache = cache.lock()?;
                Report::from_cache(&cache)
            };
            if report.checked_sections.is_empty() {
                return Err(
                    Error::invalid(SOURCE, "Сначала выполните аппаратную проверку.").into(),
                );
            }
            let rows = report.rows();
            let path = reports::export_details(
                &directory,
                "hardware",
                ticket,
                format,
                &report,
                &[
                    "Раздел",
                    "Устройство",
                    "Показатель",
                    "Значение",
                    "Единица",
                    "Статус",
                    "Источник",
                    "Подробности",
                    "Время Unix, мс",
                ],
                &rows,
            )?;
            Ok(Done::new(
                path,
                Outcome::counts("Аппаратный отчёт сохранён.", rows.len() as u64, 0, None),
            ))
        },
    )
    .await
    .map_err(|failure| failure.error)
}

fn bounded_query<T: Send + 'static>(
    active: &'static AtomicBool,
    source: &'static str,
    timeout: Duration,
    ticket: &Ticket,
    read: impl FnOnce() -> T + Send + 'static,
) -> Result<(Option<T>, Timing), Error> {
    let started = Instant::now();
    let timeout = ticket.limit_timeout(timeout);
    let timing = |status| Timing {
        source,
        status,
        duration_ms: started.elapsed().as_millis() as u64,
    };
    if ticket.cancelled() {
        return Err(Error::cancelled(SOURCE));
    }
    if timeout.is_zero() {
        return Ok((None, timing(Availability::Timeout)));
    }
    if active.swap(true, Ordering::AcqRel) {
        return Ok((None, timing(Availability::ServiceUnavailable)));
    }
    let (send, receive) = mpsc::sync_channel(1);
    let worker = std::thread::Builder::new()
        .name("aurora-diagnostics-provider".into())
        .spawn(move || {
            struct Release(&'static AtomicBool);
            impl Drop for Release {
                fn drop(&mut self) {
                    self.0.store(false, Ordering::Release);
                }
            }
            let _release = Release(active);
            let _ = send.send(read());
        });
    if worker.is_err() {
        active.store(false, Ordering::Release);
        return Ok((None, timing(Availability::InitializationFailed)));
    }
    loop {
        if ticket.cancelled() {
            return Err(Error::cancelled(SOURCE));
        }
        let remaining = timeout.saturating_sub(started.elapsed());
        if remaining.is_zero() {
            return Ok((None, timing(Availability::Timeout)));
        }
        match receive.recv_timeout(remaining.min(Duration::from_millis(25))) {
            Ok(value) => {
                if ticket.cancelled() {
                    return Err(Error::cancelled(SOURCE));
                }
                if started.elapsed() >= timeout {
                    return Ok((None, timing(Availability::Timeout)));
                }
                return Ok((Some(value), timing(Availability::Available)));
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                return Ok((None, timing(Availability::ServiceUnavailable)));
            }
            Err(mpsc::RecvTimeoutError::Timeout) => (),
        }
    }
}

#[cfg(test)]
mod report_tests {
    use super::*;
    use crate::system_diagnostics::contracts::Metric;
    #[test]
    fn standard_report_has_no_local_bus_address_or_driver_hardware_ids() {
        let mut cache = Cache::default();
        cache.sections.insert(
            Area::Graphics,
            Arc::new(Section::new(
                Area::Graphics,
                vec![Device::new(
                    "GPU",
                    vec![
                        Metric::text("Локальный адрес шины", Some("private-address"), "test")
                            .local_only(),
                        Metric::text("Модель", Some("Fixture GPU"), "test"),
                    ],
                )],
                false,
            )),
        );
        let report = Report::from_cache(&cache);
        let json = serde_json::to_string(&report).unwrap();
        assert!(!json.contains("private-address"));
        assert!(json.contains("Fixture GPU"));
        assert!(report.unchecked_sections.contains(&Area::Drivers));
        assert!(
            report
                .rows()
                .iter()
                .all(|row| !row.join("").contains("private-address"))
        );
    }
}
