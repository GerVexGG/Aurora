use super::{
    Area, Diagnostics, Section, bounded_query,
    check_registry::{Check, Mode},
    contracts::{Availability, Severity},
    drivers,
    engine::{EventBatch, ResultData},
    events, graphics, inventory,
    rules::{self, Finding, Status, finding, unknown},
    security, sensors, storage_health,
};
use crate::{
    AppState,
    aurora_core::{
        contracts::{Error, now},
        operations::{Core, Ticket},
    },
};
use std::{
    sync::{Arc, atomic::AtomicBool},
    time::Duration,
};
use tauri::{AppHandle, Manager};

const REVIEW: &str = "Откройте связанный раздел AURORA и проверьте подробности источника.";
const HISTORICAL: &str = "Результат относится к указанному сохранённому наблюдению.";
const GIB: u64 = 1024_u64.pow(3);

fn info(check: Check, title: &str, evidence: impl Into<String>, at: u64, scope: &str) -> Finding {
    finding(
        check,
        "summary",
        Status::Information,
        title,
        evidence,
        at,
        ("Сведения получены из указанного источника.", scope, REVIEW),
    )
}

pub(super) struct Context<'a> {
    pub app: &'a AppHandle,
    pub state: &'a AppState,
    pub hardware: &'a Diagnostics,
    pub core: &'a Core,
    pub base: Option<Arc<inventory::Base>>,
    pub mode: Mode,
}

fn get_base(ctx: &mut Context<'_>, ticket: &Ticket) -> Result<Arc<inventory::Base>, Error> {
    if let Some(base) = &ctx.base {
        return Ok(base.clone());
    }
    let cached = ctx.hardware.lock()?.inventory.clone();
    let base = match cached
        .filter(|base| rules::fresh(base.at, now(), 300_000) && !base.partially_available())
    {
        Some(base) => base,
        None => Arc::new(inventory::Base::load(ticket)?),
    };
    ctx.hardware.lock()?.inventory = Some(base.clone());
    ctx.base = Some(base.clone());
    Ok(base)
}

fn status(value: Severity) -> Status {
    match value {
        Severity::Healthy => Status::Healthy,
        Severity::Warning => Status::Warning,
        Severity::Critical => Status::Critical,
        Severity::Information => Status::Information,
        Severity::Unavailable => Status::Unavailable,
        Severity::Inconclusive => Status::Inconclusive,
        Severity::NotTested => Status::NotTested,
    }
}

fn hardware(
    ctx: &mut Context<'_>,
    check: Check,
    area: Area,
    ticket: &Ticket,
) -> Result<ResultData, Error> {
    let at = now();
    let mut rows = Vec::new();
    let section = match area {
        Area::Sensors => sensors::collect(ctx.state),
        Area::Drivers => {
            if ctx.mode == Mode::Quick {
                let readings =
                    super::providers::powershell(include_str!("pnp_quick.ps1"), ticket, 5, None)?;
                return Ok(quick_pnp(
                    readings.first("pnp"),
                    readings.status("pnp"),
                    now(),
                ));
            }
            let (section, device_rows) = drivers::collect(ticket)?;
            let (disabled, missing, unknown_codes) = device_rows.diagnostic_codes();
            let read = |label| {
                section
                    .devices
                    .iter()
                    .flat_map(|d| &d.metrics)
                    .find(|m| m.label == label)
                    .and_then(|m| m.value.as_deref()?.parse::<usize>().ok())
            };
            if let (Some(present), Some(faults)) = (read("Обнаружено"), read("С кодом ошибки"))
            {
                rows.extend(pnp_findings(
                    present,
                    disabled,
                    missing,
                    faults.saturating_sub(disabled + missing),
                    section.partial || unknown_codes > 0,
                    section.at,
                ));
            }
            if unknown_codes > 0 {
                rows.push(unknown(
                    check,
                    "pnp_codes",
                    at,
                    "Для части устройств неизвестен код Configuration Manager.",
                    REVIEW,
                ));
            }
            section
        }
        _ => {
            let base = get_base(ctx, ticket)?;
            match area {
                Area::Overview => base.overview(ctx.state),
                Area::Firmware => {
                    base.firmware(security::secure(base.boot, None, Availability::Unknown))
                }
                Area::Cpu => sensors::cpu(&base, ctx.state),
                Area::Memory => base.memory(ctx.state),
                Area::Graphics => graphics::collect(&base, ctx.state, ticket)?,
                Area::Storage => storage_health::collect(&base, ticket)?,
                Area::Security => security::collect(&base, ticket)?,
                _ => unreachable!(),
            }
        }
    };
    if area != Area::Drivers {
        for (index, row) in section
            .findings
            .iter()
            .filter(|r| r.source != "AURORA · состояние источников")
            .take(20)
            .enumerate()
        {
            let key = format!("provider_{index}");
            let mut result = finding(
                check,
                &key,
                status(row.status),
                &row.title,
                row.evidence.clone(),
                section.at,
                (row.explanation, row.limitations, row.recommendation),
            );
            result.source = row.source.into();
            result.confidence = row.confidence.into();
            rows.push(result);
        }
    }
    if area == Area::Storage {
        for (index, device) in section.devices.iter().take(16).enumerate() {
            let temperature = |label: &str| {
                device
                    .metrics
                    .iter()
                    .find(|metric| {
                        metric.label == label && metric.status == Availability::Available
                    })
                    .and_then(|metric| metric.value.as_deref()?.parse::<f32>().ok())
                    .filter(|v| v.is_finite())
            };
            if let Some((current, limit)) = temperature("Текущая температура · Composite")
                .zip(temperature("Порог предупреждения"))
                .filter(|(current, limit)| current >= limit)
            {
                rows.push(finding(check, &format!("device_temperature_{index}"), Status::Warning,
                    "Composite достиг порога производителя", format!("{current:.0} °C, порог {limit:.0} °C"),
                    section.at, ("Сравнены Composite и WCTEMP одного контроллера.",
                        "Разовый замер зависит от нагрузки. История температуры нужна для оценки продолжительности.",
                        "Откройте состояние накопителя и проверьте температуру при обычной работе.")));
            }
        }
    }
    rows.extend(safe_hardware(check, &section, ctx.base.as_deref()));
    if section.partial && rows.iter().all(|item| item.status.observed()) {
        rows.push(unknown(
            check,
            "partial",
            section.at,
            "Часть аппаратных источников не вернула сведения.",
            REVIEW,
        ));
    }
    Ok(ResultData::new(rows, section.partial))
}

fn quick_pnp(source: &serde_json::Value, status: Availability, at: u64) -> ResultData {
    use super::providers::uint;
    let check = Check::Drivers;
    let fields = (
        uint(source, "Present"),
        uint(source, "Disabled"),
        uint(source, "Missing"),
        uint(source, "Other"),
        uint(source, "Unknown"),
        source["Capped"].as_bool(),
    );
    if let (
        Some(present),
        Some(disabled),
        Some(missing),
        Some(other),
        Some(unknown_codes),
        Some(capped),
    ) = fields
        && present <= 2048
        && unknown_codes <= 2048
        && disabled.saturating_add(missing).saturating_add(other) <= present
        && status == Availability::Available
    {
        let partial = capped || unknown_codes != 0;
        let mut rows = pnp_findings(
            present as usize,
            disabled as usize,
            missing as usize,
            other as usize,
            partial,
            at,
        );
        if partial {
            rows.push(unknown(
                check,
                "pnp_coverage",
                at,
                "Список устройств ограничен или часть состояний неизвестна.",
                REVIEW,
            ));
        }
        return ResultData::new(rows, partial);
    }
    provider_unavailable(check, status, at)
}

fn provider_unavailable(check: Check, status: Availability, at: u64) -> ResultData {
    ResultData::provider_unavailable(
        check,
        super::contracts::Timing {
            source: check.descriptor().source,
            status,
            duration_ms: 0,
        },
        at,
        status.label(),
    )
}

fn cache_observation(
    check: Check,
    title: &str,
    evidence: String,
    observed_at: Option<u64>,
    current: u64,
    scope: &str,
) -> Finding {
    let Some(at) = observed_at else {
        return unknown(
            check,
            "summary",
            0,
            "Время инвентаризации не подтверждено.",
            REVIEW,
        );
    };
    if !rules::fresh(at, current, 900_000) {
        return finding(
            check,
            "summary",
            Status::Inconclusive,
            title,
            evidence,
            at,
            ("Сохранено последнее наблюдение.", "Снимок устарел.", REVIEW),
        );
    }
    info(check, title, evidence, at, scope)
}

fn pnp_findings(
    present: usize,
    disabled: usize,
    missing: usize,
    other: usize,
    partial: bool,
    at: u64,
) -> Vec<Finding> {
    let check = Check::Drivers;
    vec![
        finding(
            check,
            "pnp_status",
            if partial && other == 0 {
                Status::Inconclusive
            } else {
                rules::device_error(if other > 0 { 1 } else { 0 })
            },
            "Подтверждённые коды устройств",
            format!("Устройств {present}. Кодов, кроме 0, 22 и 28: {other}."),
            at,
            (
                "Код Configuration Manager отражает состояние конкретного устройства.",
                "Сводка не устанавливает причину кода.",
                "Откройте список устройств и свойства строки с кодом.",
            ),
        ),
        finding(
            check,
            "pnp_missing",
            if partial && missing == 0 {
                Status::Inconclusive
            } else {
                rules::device_error(if missing > 0 { 28 } else { 0 })
            },
            "Отсутствующий драйвер",
            format!("Код 28 у {missing} устройств."),
            at,
            (
                "Windows обозначает кодом 28 отсутствие установленного драйвера.",
                "Точный выбор драйвера зависит от устройства.",
                REVIEW,
            ),
        ),
        finding(
            check,
            "pnp_disabled",
            rules::device_error(22),
            "Отключённые устройства",
            format!("Код 22 у {disabled} устройств."),
            at,
            (
                "Windows сообщает отключённое состояние.",
                "Отключение может быть намеренным.",
                REVIEW,
            ),
        ),
    ]
}

fn safe_hardware(check: Check, section: &Section, base: Option<&inventory::Base>) -> Vec<Finding> {
    let mut rows = Vec::new();
    let keys: &[&str] = match check {
        Check::Hardware => &[
            "Windows",
            "Сборка",
            "Материнская плата",
            "Модель",
            "Установлено",
            "Гипервизор обнаружен Windows",
        ],
        Check::Firmware => &[
            "Версия BIOS",
            "Модель платы",
            "Режим загрузки",
            "Secure Boot включён",
            "TPM",
        ],
        Check::Cpu => &[
            "Физические ядра",
            "Логические процессоры",
            "Архитектура",
            "Базовая частота CPUID",
            "Наборы инструкций",
        ],
        Check::Memory => &[
            "Установлено",
            "Модулей",
            "Ёмкость",
            "Тип",
            "Заявленная скорость",
            "Настроенная скорость",
            "Активный профиль XMP / EXPO",
        ],
        Check::Graphics => &[
            "DirectX Feature Level (проверка D3D11)",
            "Выделенная видеопамять",
            "Текущее поколение",
            "Текущие линии",
            "Resizable BAR · активно",
        ],
        Check::Smart => &[
            "Текущая температура · Composite",
            "Порог предупреждения",
            "Критический порог",
            "Critical Warning",
            "Media and Data Integrity Errors",
        ],
        Check::Security => &["HVCI работает", "VBS", "Code Integrity", "TPM 2.0 готов"],
        Check::Sensors => &[
            "Версия Sidecar",
            "Версия LibreHardwareMonitor",
            "Watchdog",
            "CPU Package",
            "Последний зарегистрированный отказ",
        ],
        _ => &[],
    };
    let mut metrics: Vec<_> = section
        .devices
        .iter()
        .enumerate()
        .flat_map(|(index, device)| {
            let id = device.comparison_id.as_deref();
            device
                .metrics
                .iter()
                .filter(move |_| check != Check::Memory || index == 0 || id.is_some())
                .map(move |metric| (id, metric))
        })
        .filter(|(_, metric)| !metric.local_only && keys.contains(&metric.label.as_str()))
        .collect();
    if check == Check::Memory {
        metrics.sort_by(|(aid, am), (bid, bm)| aid.cmp(bid).then_with(|| am.label.cmp(&bm.label)));
    }
    for (i, (identity, metric)) in metrics.into_iter().take(30).enumerate() {
        let timestamp = metric
            .measured_at
            .or_else(|| base.map(|b| b.at))
            .unwrap_or(section.at);
        let availability = if metric.status == Availability::Available && metric.value.is_some() {
            Status::Information
        } else {
            Status::Unavailable
        };
        let value = metric.value.as_deref().unwrap_or("Н/Д");
        let evidence = format!("{value} {}", metric.unit.unwrap_or(""));
        let limit = if metric.measured_at.is_some() {
            "Снимок момента наблюдения. Изменение нагрузки требует сопоставимого прогона."
        } else {
            "Фиксируется значение поддерживаемого источника в пределах проверки."
        };
        let key = if check == Check::Memory {
            format!("memory:{}:{}", identity.unwrap_or("system"), metric.label)
        } else {
            format!("metric_{i}_{}", metric.label)
        };
        let mut result = finding(
            check,
            &key,
            availability,
            &metric.label,
            evidence.trim(),
            timestamp,
            (
                metric
                    .reason
                    .as_deref()
                    .unwrap_or("Источник вернул указанное значение."),
                limit,
                REVIEW,
            ),
        );
        result.source = metric.source.into();
        rows.push(result);
    }
    rows
}

pub(super) fn collect(
    ctx: &mut Context<'_>,
    check: Check,
    ticket: &Ticket,
) -> Result<ResultData, Error> {
    if let Some(area) = check.descriptor().hardware {
        return hardware(ctx, check, area, ticket);
    }
    let at = now();
    let missing =
        |reason, link| ResultData::new(vec![unknown(check, "source", at, reason, link)], true);
    let mut rows = Vec::new();
    let mut partial = false;
    match check {
        Check::Load => {
            let load = ctx
                .state
                .history_buffer
                .try_read()
                .ok()
                .and_then(|v| v.back().cloned())
                .filter(|p| rules::fresh(p.timestamp.saturating_mul(1000), at, 8_000));
            if let Some((p, cpu)) = load
                .as_ref()
                .and_then(|p| Some((p, p.cpu_usage?)))
                .filter(|(p, cpu)| cpu.is_finite() && p.ram_used_percent.is_finite())
            {
                rows.push(info(
                    check,
                    "Наблюдаемая нагрузка",
                    format!("CPU {:.1}% · RAM {:.1}%", cpu, p.ram_used_percent),
                    p.timestamp * 1000,
                    "Краткий замер не подтверждает длительную перегрузку.",
                ));
            } else {
                rows.push(unknown(
                    check,
                    "cpu_sample",
                    at,
                    "В системной телеметрии нет свежего снимка CPU.",
                    "Откройте аппаратные датчики и повторите проверку.",
                ));
                partial = true;
            }
            let mut has_ram = false;
            if let Ok(mut sys) = ctx.state.sys.try_lock() {
                sys.refresh_memory();
                let (total, used) = (sys.total_memory(), sys.used_memory());
                if total > 0 && used <= total {
                    let mut row = info(
                        check,
                        "Память Windows",
                        format!(
                            "Используется {} из {} МиБ",
                            used / (1024 * 1024),
                            total / (1024 * 1024)
                        ),
                        at,
                        "Объём включает память, доступную ОС.",
                    );
                    row.key = "ram".into();
                    rows.push(row);
                    has_ram = true;
                }
            }
            if !has_ram {
                rows.push(unknown(
                    check,
                    "ram",
                    now(),
                    "Память Windows не измерена.",
                    REVIEW,
                ));
                partial = true;
            }
        }
        Check::Volumes => {
            static ACTIVE: AtomicBool = AtomicBool::new(false);
            let (result, timing) = bounded_query(
                &ACTIVE,
                check.descriptor().source,
                Duration::from_secs(4),
                ticket,
                || {
                    let mut disks = sysinfo::Disks::new();
                    disks.refresh(false);
                    disks
                        .list()
                        .iter()
                        .filter(|d| !d.is_removable())
                        .filter_map(|d| {
                            let path = d.mount_point().to_str()?;
                            let bytes = path.as_bytes();
                            if bytes.len() != 3
                                || !bytes[0].is_ascii_alphabetic()
                                || bytes[1] != b':'
                            {
                                return None;
                            }
                            #[cfg(windows)]
                            {
                                use windows::{
                                    Win32::Storage::FileSystem::GetDriveTypeW, core::PCWSTR,
                                };
                                let root: Vec<u16> = path.encode_utf16().chain([0]).collect();
                                if unsafe { GetDriveTypeW(PCWSTR(root.as_ptr())) } != 3 {
                                    return None;
                                }
                            }
                            Some((char::from(bytes[0]), d.available_space(), d.total_space()))
                        })
                        .take(32)
                        .collect::<Vec<_>>()
                },
            )?;
            let Some(volumes) = result.filter(|r| !r.is_empty()) else {
                return Ok(ResultData::provider_unavailable(
                    check,
                    timing,
                    at,
                    "Нет доступной сводки фиксированных томов.",
                ));
            };
            for (letter, free, total) in volumes {
                let state = rules::low_free(free, total);
                rows.push(finding(
                    check,
                    &format!("volume_{letter}"),
                    match state {
                        Some(true) => Status::Warning,
                        Some(false) => Status::Healthy,
                        None => Status::Inconclusive,
                    },
                    &format!("Свободное место {letter}:"),
                    format!(
                        "{:.1} из {:.1} ГиБ",
                        free as f64 / GIB as f64,
                        total as f64 / GIB as f64
                    ),
                    at,
                    (
                        "Ориентир AURORA для обзора: менее 10 ГиБ и не более 10%.",
                        "Рабочее пространство зависит от задач, квот и временных файлов.",
                        "Откройте Накопители и проверьте использование места.",
                    ),
                ));
            }
        }
        Check::PlatformSecurity => {
            let check_data = security::guard_only(ticket)?;
            let status = check_data.status("device_guard");
            if status != Availability::Available {
                return Ok(provider_unavailable(check, status, now()));
            }
            let d = check_data.first("device_guard");
            if let Some(vbs) =
                super::providers::uint(d, "VirtualizationBasedSecurityStatus").filter(|v| *v <= 2)
            {
                let hvci = d["SecurityServicesRunning"]
                    .as_array()
                    .map(|v| v.iter().any(|id| id.as_u64() == Some(2)));
                rows.push(info(
                    check,
                    "VBS и HVCI",
                    format!(
                        "VBS: {} · HVCI: {}",
                        ["выключена", "настроена, не запущена", "работает"][vbs as usize],
                        hvci.map_or("Н/Д", |yes| if yes {
                            "работает"
                        } else {
                            "не запущена"
                        })
                    ),
                    now(),
                    "Состояние в текущей сессии Windows.",
                ));
                partial = hvci.is_none();
            } else {
                return Ok(missing("Win32_DeviceGuard не сообщил состояние.", REVIEW));
            }
        }
        Check::StorageIndex => {
            let cached = ctx
                .state
                .storage_scanner
                .indexes
                .lock()
                .ok()
                .and_then(|items| items.back().cloned());
            let Some((id, index)) = cached else {
                return Ok(missing(
                    "В сеансе нет готового индекса.",
                    "Откройте ранее проанализированный накопитель.",
                ));
            };
            let date = index.coverage.end_ms;
            let (large, capped) =
                crate::storage_intelligence::insights::diagnostic_large_files(&index);
            partial = index.is_partial || capped || !rules::fresh(date, at, 900_000);
            let duplicates = ctx
                .app
                .state::<crate::storage_intelligence::StorageTools>()
                .diagnostic_duplicates(id);
            rows.push(info(
                check,
                "Снимок Storage",
                format!(
                    "Файлов {} · файлов от 1 ГиБ в просмотренной части {large} · папок {} · случаев ограничений {} · дубликаты {}",
                    index.root.file_count,
                    index.coverage.dirs,
                    index.coverage.counts.iter().sum::<u64>(),
                    duplicates.map_or_else(
                        || "поиск не выполнялся".into(),
                        |(groups, copies, partial)| format!(
                            "{groups} групп, {copies} копий{}",
                            if partial { " · частично" } else { "" }
                        )
                    )
                ),
                date,
                HISTORICAL,
            ));
        }
        Check::Processes => {
            static ACTIVE: AtomicBool = AtomicBool::new(false);
            let (data, timing) = bounded_query(
                &ACTIVE,
                check.descriptor().source,
                Duration::from_secs(6),
                ticket,
                crate::process_intelligence::ProcessIntelligence::diagnostic_recording,
            )?;
            let Some(data) = data else {
                return Ok(ResultData::provider_unavailable(
                    check,
                    timing,
                    at,
                    "Не удалось прочитать готовую запись вовремя.",
                ));
            };
            let Some(data) = data? else {
                return Ok(missing(
                    "Подходящей записи наблюдения нет.",
                    "Запустите ограниченную запись в Process Intelligence.",
                ));
            };
            partial =
                data.unidentified + data.unsampled + data.missing_frames + data.unavailable_fields
                    > 0;
            rows.push(info(check,"Покрытие записи",format!("Измерений {} · неизвестная идентичность {} · недоступных полей {} · иных недоступных строк {} · оценка пропущенных кадров {} · подтверждённых завершений {} · {} с",
                data.rows,data.unidentified,data.unavailable_fields,data.unsampled,data.missing_frames,data.exits,data.duration_ms/1000),data.at,HISTORICAL));
            for (key, title, value, unit, limits, action) in data.findings {
                rows.push(finding(
                    check,
                    key,
                    Status::Information,
                    title,
                    format!("{value:.2} {unit}"),
                    data.at,
                    (
                        "Правило Process Intelligence выявило закономерность в сохранённой записи.",
                        limits,
                        action,
                    ),
                ));
            }
        }
        Check::Services => {
            static ACTIVE: AtomicBool = AtomicBool::new(false);
            let token = ticket.clone();
            let (data, timing) = bounded_query(
                &ACTIVE,
                check.descriptor().source,
                Duration::from_secs(7),
                ticket,
                move || crate::services_manager::diagnostic_counts(&token),
            )?;
            let Some(data) = data else {
                return Ok(ResultData::provider_unavailable(
                    check,
                    timing,
                    at,
                    "SCM не завершил запрос вовремя.",
                ));
            };
            let (count, faults, manual, incomplete) = data?;
            partial = incomplete;
            rows.push(finding(check,"scm_exit",if faults > 0 {Status::Warning}else{Status::Information},
                "Коды завершения служб", format!("Служб {count} · ненулевых исходов {faults} · остановленных Manual {manual}"),
                at,("Службы оценены по коду завершения SCM.",
                    "Ручные службы могут штатно быть остановлены. Ненулевой код требует проверки контекста.",
                    "Проверьте свойства и события службы в Service Inspector.")));
        }
        Check::Applications => {
            let Some((count, skipped, incomplete, observed_at)) = ctx
                .app
                .state::<Arc<crate::app_manager::Apps>>()
                .diagnostic_counts()
            else {
                return Ok(missing(
                    "App Manager ещё не построил список.",
                    "Откройте App Manager и обновите инвентаризацию.",
                ));
            };
            partial = incomplete || skipped > 0 || !rules::fresh(observed_at, at, 900_000);
            rows.push(cache_observation(
                check,
                "Кеш приложений",
                format!("Записей {count} · пропущено {skipped}"),
                Some(observed_at),
                at,
                "Результат последней инвентаризации App Manager.",
            ));
            if let Some((observed, missing, unavailable, incomplete)) = ctx
                .app
                .state::<Arc<crate::cleanup_center::Plans>>()
                .diagnostic_leftovers()
            {
                partial |= incomplete || !rules::fresh(observed, at, 900_000);
                rows.push(finding(check, "leftovers", Status::Information, "Зарегистрированные цели по прошлой проверке",
                    format!("Отсутствие подтверждено для {missing} объектов. Недоступно {unavailable}."),
                    observed, ("Повторно использован результат App Leftovers.", "Отсутствие объекта в момент проверки не подтверждает, что запись можно удалить.",
                        "Откройте App Inspector или App Leftovers и проверьте основание отдельной строки.")));
            }
        }
        Check::Startup => {
            let cache = crate::STARTUP_SNAPSHOT.try_lock().ok();
            let Some(data) = cache.as_deref() else {
                return Ok(missing("Снимок автозагрузки недоступен.", REVIEW));
            };
            partial = data
                .observed_at
                .is_none_or(|observed| !rules::fresh(observed, at, 900_000));
            rows.push(cache_observation(
                check,
                "Кеш автозагрузки",
                format!(
                    "Записей {} · активных {} · записей без подтверждённого файла {}",
                    data.items.len(),
                    data.items.values().filter(|e| e.enabled).count(),
                    data.items
                        .values()
                        .filter(|e| !e.file_exists && !e.phantom)
                        .count()
                ),
                data.observed_at,
                at,
                "Отсутствие подтверждения включает недоступные и необычные цели.",
            ));
        }
        Check::Cleanup => {
            let Some((age, objects)) = ctx
                .app
                .state::<Arc<crate::cleanup_center::Plans>>()
                .diagnostic_preview()
            else {
                return Ok(missing(
                    "Нет действующего предварительного анализа.",
                    "Откройте Центр очистки для отдельного предпросмотра.",
                ));
            };
            rows.push(info(
                check,
                "Предварительный анализ",
                format!("Кандидатов {objects}"),
                at.saturating_sub(age),
                "Кандидаты требуют проверки. Объёмы разных анализов могут пересекаться.",
            ));
        }
        Check::Network | Check::ExternalNetwork => {
            for signal in crate::network_intelligence::diagnostic_signals(
                ticket,
                check == Check::ExternalNetwork,
            )? {
                let status = match signal.status {
                    "healthy" => Status::Healthy,
                    "warning" => Status::Warning,
                    "critical" => Status::Warning,
                    "unavailable" => Status::Unavailable,
                    "inconclusive" => Status::Inconclusive,
                    _ => Status::NotTested,
                };
                partial |= !status.observed();
                rows.push(finding(
                    check,
                    signal.title,
                    status,
                    signal.title,
                    signal.evidence,
                    at,
                    (
                        "Использовано правило Network Diagnostics.",
                        signal.limits,
                        signal.action,
                    ),
                ));
            }
        }
        Check::Events => {
            let (groups, unavailable_channels, capped_channels) = events::collect(ticket)?;
            let repetitions = groups.iter().map(|g| g.count).sum::<usize>();
            let mut result = ResultData::new(
                vec![info(
                    check,
                    "Системные события",
                    format!(
                        "{repetitions} событий · {} групп · недоступных каналов {unavailable_channels} · ограниченных каналов {capped_channels}",
                        groups.len()
                    ),
                    at,
                    "Группы по поставщику, коду и уровню. Связь с конкретным устройством без структурированного подтверждения не установлена.",
                )],
                unavailable_channels + capped_channels > 0,
            );
            result.events = Some(EventBatch {
                groups,
                unavailable_channels,
                capped_channels,
            });
            return Ok(result);
        }
        Check::Aurora => {
            let history = ctx.core.history().is_ok();
            let ops = ctx.core.list().is_ok();
            let settings = crate::settings::core_polling_rate().is_ok();
            partial = !history || !ops || !settings;
            rows.push(info(check,"Локальное состояние AURORA",format!("Operations {} · History {} · настройки {} · аппаратный кеш {}",
                if ops {"доступен"}else{"Н/Д"},if history {"доступна"}else{"Н/Д"},if settings {"прочитаны"}else{"Н/Д"},
                if ctx.hardware.lock()?.inventory.is_some() {"заполнен"}else{"пуст"}),at,
                "Чтение настроек не проверяет запись. Отказы Sidecar и версии доступны также в разделе «Датчики»."));
        }
        _ => unreachable!(),
    };
    Ok(ResultData::new(rows, partial))
}

#[cfg(test)]
mod integrity_tests {
    use super::*;
    use crate::system_diagnostics::{
        contracts::{Device, Metric},
        engine::Execution,
    };
    use serde_json::json;

    #[test]
    fn pnp_preserves_observed_failures_and_marks_unseen_coverage() {
        let mut sample = json!({"Present": 3, "Disabled": 0, "Missing": 0, "Other": 1, "Unknown": 1, "Capped": false});
        let result = quick_pnp(&sample, Availability::Available, 123);
        assert_eq!(result.execution, Execution::Partial);
        assert_eq!(result.findings[0].status, Status::Warning);
        assert_eq!(result.findings[1].status, Status::Inconclusive);
        sample["Unknown"] = json!(0);
        sample["Capped"] = json!(true);
        assert_eq!(
            quick_pnp(&sample, Availability::Available, 123).execution,
            Execution::Partial
        );
        sample["Capped"] = json!(false);
        assert_eq!(
            quick_pnp(&sample, Availability::Available, 123).findings[1].status,
            Status::Healthy
        );
        assert_eq!(
            quick_pnp(&json!({}), Availability::Available, 123).execution,
            Execution::Unavailable
        );
    }

    #[test]
    fn cached_observations_keep_the_original_time_and_mark_staleness() {
        let read = |at, current| {
            cache_observation(
                Check::Applications,
                "App Manager",
                "0 записей".into(),
                at,
                current,
                "fixture",
            )
        };
        let fresh = read(Some(5), 50);
        assert_eq!((fresh.at, fresh.status), (5, Status::Information));
        let stale = read(Some(5), 900_010);
        assert_eq!((stale.at, stale.status), (5, Status::Inconclusive));
        assert_eq!(serde_json::to_value(stale).unwrap()["at"], 5);
        assert_eq!(
            (read(None, 50).at, read(None, 50).status),
            (0, Status::Unavailable)
        );
    }

    #[test]
    fn dimm_comparison_keys_are_stable_under_reordering() {
        let sys = Device::new("Память Windows", vec![]);
        let card = |slot: &str, value| {
            let mut d = Device::new(
                slot,
                vec![Metric::number(
                    "Заявленная скорость",
                    Some(value),
                    "MT/s",
                    "SMBIOS",
                )],
            );
            d.comparison_id = Some(slot.into());
            d
        };
        let before = Section::new(
            Area::Memory,
            vec![sys.clone(), card("A", 3200), card("B", 4000)],
            false,
        );
        let after = Section::new(
            Area::Memory,
            vec![sys, card("B", 4000), card("A", 3200)],
            false,
        );
        let stable = |section| {
            safe_hardware(Check::Memory, section, None)
                .into_iter()
                .map(|r| (r.key, r.evidence))
                .collect::<Vec<_>>()
        };
        assert_eq!(stable(&before), stable(&after));
        assert_ne!(stable(&after)[0].0, stable(&after)[1].0);
    }

    #[test]
    fn platform_security_provider_timeout_remains_timed_out() {
        let timed_out = provider_unavailable(Check::PlatformSecurity, Availability::Timeout, 8);
        let denied = provider_unavailable(Check::PlatformSecurity, Availability::AccessDenied, 8);
        assert_eq!(timed_out.execution, Execution::TimedOut);
        assert_eq!(denied.execution, Execution::Unavailable);
        assert_ne!(
            timed_out.findings[0].explanation,
            denied.findings[0].explanation
        );
    }
}
