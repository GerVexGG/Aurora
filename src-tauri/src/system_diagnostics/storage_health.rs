use super::{
    Area, Section, bounded_query,
    contracts::{Availability as A, Device, Finding, Metric, Severity, safe_text},
    graphics::same_name,
    inventory::{Base, DISK, allocation_mode},
    providers::{self, string, uint},
};
use crate::{
    aurora_core::{contracts::Error, operations::Ticket},
    storage_smart::{self, SmartDiskMetrics},
};
use std::{sync::atomic::AtomicBool, time::Duration};

const SMART: &str = "NVMe · SMART / Health Information Log";
const IDENTIFY: &str = "NVMe · Identify Controller";
const MEDIA: &str = "CIM · MSFT_PhysicalDisk";

fn matches_disk(number: Option<u64>, name: &str, record: &SmartDiskMetrics) -> bool {
    number
        .zip(record.device_id.map(u64::from))
        .is_some_and(|(a, b)| a == b)
        && same_name(name, &record.model)
}

fn health(n: Option<u64>) -> Option<&'static str> {
    match n? {
        0 => Some("В норме"),
        1 => Some("Предупреждение"),
        2 => Some("Нездоров"),
        5 => Some("Состояние неизвестно"),
        _ => None,
    }
}

fn smart_metrics(record: Option<&SmartDiskMetrics>, status: A) -> Vec<Metric> {
    let nvme = record.and_then(|r| r.nvme.as_ref());
    let Some((record, log)) = record.zip(nvme) else {
        return vec![Metric::unavailable(
            "SMART и температура контроллера",
            SMART,
            if status == A::Available {
                A::Unknown
            } else {
                status
            },
            "Стандартный NVMe журнал недоступен или не сопоставлен с этим устройством. Сведения Windows отображаются отдельно.",
        )];
    };
    let channel = |kind: &str| {
        record
            .temperature_channels
            .iter()
            .find(|c| c.kind == kind)
            .map(|c| c.temp_c)
    };
    let mut metrics = vec![
        Metric::number(
            "Текущая температура · Composite",
            record.temp_c,
            "°C",
            SMART,
        ),
        Metric::number(
            "Порог предупреждения",
            channel("warning_limit"),
            "°C",
            IDENTIFY,
        ),
        Metric::number(
            "Критический порог",
            channel("critical_limit"),
            "°C",
            IDENTIFY,
        ),
        Metric::number("Наработка", record.power_on_hours, "ч", SMART),
        Metric::number("Включения", record.power_cycles, "циклов", SMART),
        Metric::number(
            "Прочитано",
            record
                .read_tb
                .filter(|n| n.is_finite())
                .map(|n| format!("{n:.3}")),
            "TB",
            SMART,
        ),
        Metric::number(
            "Записано",
            record
                .tbw_tb
                .filter(|n| n.is_finite())
                .map(|n| format!("{n:.3}")),
            "TB",
            SMART,
        ),
        Metric::number(
            "Оценка израсходованного ресурса · Percentage Used",
            Some(log.percentage_used),
            "%",
            SMART,
        ),
        Metric::number(
            "Доступный резерв · Available Spare",
            record.available_spare,
            "%",
            SMART,
        ),
        Metric::number("Порог резерва", Some(log.spare_threshold), "%", SMART),
        Metric::text(
            "Critical Warning",
            Some(format!("0x{:02X}", log.critical_warning)),
            SMART,
        ),
        Metric::number(
            "Media and Data Integrity Errors",
            log.media_errors,
            "ошибок",
            SMART,
        ),
    ];
    metrics.extend(
        record
            .temperature_channels
            .iter()
            .filter(|c| c.kind == "sensor")
            .take(8)
            .map(|c| {
                Metric::number(
                    &format!("Дополнительный датчик {}", c.index),
                    Some(c.temp_c),
                    "°C",
                    SMART,
                )
            }),
    );
    metrics
}

fn smart_finding(record: &SmartDiskMetrics, name: &str) -> Option<Finding> {
    let log = record.nvme.as_ref()?;
    let warning = log.critical_warning;
    let historical = log.media_errors.is_some_and(|value| value > 0);
    let status = if warning & 0b0000_1100 != 0 {
        Severity::Critical
    } else if warning != 0 || historical {
        Severity::Warning
    } else if log.media_errors.is_some() {
        Severity::Healthy
    } else {
        Severity::Inconclusive
    };
    Some(Finding {
        title: format!("{name} · журнал NVMe SMART"),
        category: "Накопители",
        status,
        source: SMART,
        evidence: format!(
            "Critical Warning 0x{warning:02X} · Media and Data Integrity Errors {}.",
            log.media_errors
                .map_or_else(|| "Н/Д".into(), |v| v.to_string())
        ),
        explanation: match status {
            Severity::Critical => {
                "Контроллер сообщил об ухудшении надёжности или режиме только чтения."
            }
            Severity::Warning => {
                "Контроллер вернул предупреждение или накопленные ошибки целостности данных."
            }
            _ => "В текущем журнале контроллера активные биты предупреждений отсутствуют.",
        },
        confidence: "Высокая для полей журнала",
        limitations: "Снимок не прогнозирует остаточный срок службы. Счётчик ошибок накопительный.",
        recommendation: match status {
            Severity::Critical | Severity::Warning => {
                "Проверьте актуальность резервной копии и журнал устройства в официальной утилите поставщика."
            }
            _ => "Сравнивайте снимки при плановых проверках по необходимости.",
        },
    })
}

pub fn collect(base: &Base, ticket: &Ticket) -> Result<Section, Error> {
    static SMART_JOB: AtomicBool = AtomicBool::new(false);
    let (records, timing) =
        bounded_query(&SMART_JOB, SMART, Duration::from_secs(6), ticket, || {
            storage_smart::query_physical_disks_smart_cached(false)
        })?;
    let records = records.unwrap_or_default();
    let media = providers::powershell(include_str!("storage_media.ps1"), ticket, 6, None)?;
    let rows = base.wmi.rows("disks");
    let mut result = Section::new(
        Area::Storage,
        Vec::new(),
        base.wmi.status("disks") != A::Available || timing.status != A::Available,
    );
    result
        .timings
        .extend([timing, media.timing("media", MEDIA)]);
    let mut used = vec![false; records.len()];
    for row in rows.iter().take(64) {
        let number = uint(row, "Number");
        let size = uint(row, "Size");
        let name = string(row, "FriendlyName").unwrap_or_else(|| "Накопитель Windows".into());
        let bus = allocation_mode(row);
        let matches = records
            .iter()
            .enumerate()
            .filter(|(_, record)| matches_disk(number, &name, record))
            .collect::<Vec<_>>();
        let record = match matches.as_slice() {
            [(idx, record)] if !used[*idx] => {
                used[*idx] = true;
                Some(*record)
            }
            _ => None,
        };
        let media_matches = media
            .rows("media")
            .iter()
            .filter(|physical| {
                size.is_some()
                    && uint(physical, "Size") == size
                    && string(physical, "FriendlyName").is_some_and(|n| same_name(&n, &name))
            })
            .collect::<Vec<_>>();
        let unique_size_and_name = rows
            .iter()
            .filter(|r| {
                uint(r, "Size") == size
                    && string(r, "FriendlyName").is_some_and(|n| same_name(&n, &name))
            })
            .count()
            == 1;
        let media_type = match media_matches.as_slice() {
            [physical] if unique_size_and_name => match uint(physical, "MediaType") {
                Some(3) => Some("HDD"),
                Some(4) => Some("SSD"),
                Some(5) => Some("SCM"),
                _ => None,
            },
            _ => None,
        };
        let reported_health = uint(row, "HealthStatus");
        let mut metrics = vec![
            Metric::text("Интерфейс", bus, DISK),
            Metric::text("Тип носителя", media_type, MEDIA).provider(media.status("media")),
            Metric::number("Ёмкость", size, "Б", DISK),
            Metric::text("Версия firmware", string(row, "FirmwareVersion"), DISK),
            Metric::text("Состояние по Windows", health(reported_health), DISK),
            Metric::unavailable(
                "Фактическая скорость накопителя",
                DISK,
                A::Unsupported,
                "Доступные сведения описывают интерфейс. Измерение скорости потребовало бы отдельного теста.",
            ),
        ];
        let virtual_disk = matches!(
            bus,
            Some("Виртуальный" | "Файловый виртуальный" | "Storage Spaces" | "iSCSI")
        );
        if !virtual_disk {
            metrics.extend(smart_metrics(record, timing.status));
        }
        if let Some(finding) = record.and_then(|disk| smart_finding(disk, &name)) {
            result.findings.push(finding);
        }
        result.devices.push(Device::new(name, metrics));
    }
    for (_, record) in records
        .iter()
        .enumerate()
        .filter(|(idx, _)| !used[*idx])
        .take(16)
    {
        if record.nvme.is_none() {
            continue;
        }
        let name = safe_text(&record.model).unwrap_or_else(|| "NVMe".into());
        let mut metrics = vec![
            Metric::number(
                "Номер физического устройства Windows",
                record.device_id,
                "номер",
                SMART,
            ),
            Metric::text("Версия firmware", safe_text(&record.firmware), IDENTIFY),
            Metric::unavailable(
                "Связь с инвентаризацией Windows",
                DISK,
                A::Unknown,
                "Номер и модель не совпали однозначно. Снимок контроллера показан отдельно.",
            ),
        ];
        metrics.extend(smart_metrics(Some(record), timing.status));
        result.findings.extend(smart_finding(record, &name));
        result
            .devices
            .push(Device::new(format!("{name} · отдельный журнал"), metrics));
    }
    if result.devices.is_empty() {
        result.devices.push(Device::new(
            "Накопители",
            vec![Metric::text("Список", None::<String>, DISK).provider(base.wmi.status("disks"))],
        ));
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{StorageTemperatureChannel, storage_smart::NvmeHealth};

    #[test]
    fn composite_is_not_maximum_sensor_or_limit() {
        let disk = SmartDiskMetrics {
            model: "fixture".into(),
            device_id: Some(2),
            temp_c: Some(48),
            nvme: Some(NvmeHealth {
                percentage_used: 3,
                critical_warning: 0,
                spare_threshold: 10,
                media_errors: Some(0),
            }),
            temperature_channels: [
                ("sensor", 71.0),
                ("warning_limit", 84.0),
                ("critical_limit", 89.0),
            ]
            .into_iter()
            .enumerate()
            .map(|(index, (kind, temp_c))| StorageTemperatureChannel {
                index: index as u32,
                name: String::new(),
                kind: kind.into(),
                temp_c,
            })
            .collect(),
            ..Default::default()
        };
        assert!(matches_disk(Some(2), "fixture", &disk));
        assert!(!matches_disk(Some(3), "fixture", &disk));
        assert!(!matches_disk(Some(2), "other model", &disk));
        let metrics = smart_metrics(Some(&disk), A::Available);
        assert_eq!(metrics[0].value.as_deref(), Some("48"));
        assert_eq!(metrics[1].value.as_deref(), Some("84"));
        assert_eq!(metrics[2].value.as_deref(), Some("89"));
        assert_eq!(metrics.last().unwrap().value.as_deref(), Some("71"));
    }
}
