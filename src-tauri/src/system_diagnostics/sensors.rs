use super::{
    Area, Section,
    contracts::{Availability as A, Device, Finding, Metric, Severity, Timing, safe_text},
    inventory::{Base, CPU, core_classes, positive},
    native,
    providers::{string, uint},
};
use crate::{
    AppState, CpuPackageUnavailable, GpuTelemetry, HardwareTelemetry, HwmonStatus,
    aurora_core::contracts::now,
};
use std::time::{Duration, Instant};

pub(super) const SIDECAR: &str = "Hardware Sidecar · LibreHardwareMonitor";

pub(super) struct Snapshot {
    pub data: Option<HardwareTelemetry>,
    status: A,
    watchdog: HwmonStatus,
    failure: Option<crate::hwmon_diagnostics::Failure>,
}

impl Snapshot {
    pub fn read(state: &AppState) -> Self {
        let Ok(wd) = state.hwmon_watchdog.lock() else {
            return Self {
                data: None,
                status: A::InitializationFailed,
                watchdog: HwmonStatus::Offline,
                failure: None,
            };
        };
        let data = crate::hwmon_current_generation(&wd, &state.hw_telemetry);
        let (live, _) = crate::check_sidecar_child_live(&state.hw_sidecar_child, false);
        let (stale, _) = crate::compute_hwmon_staleness(&wd, live, Instant::now());
        let status = if matches!(wd.status, HwmonStatus::DriverBlocked) {
            A::DriverBlocked
        } else if data.is_none() && wd.last_failure.as_ref().is_some_and(|f| f.code == Some(5)) {
            A::AccessDenied
        } else if data.is_some() && (!live || stale) {
            A::Stale
        } else if data.is_some() && live {
            A::Available
        } else if wd.last_failure.is_some() && matches!(wd.status, HwmonStatus::Offline) {
            A::InitializationFailed
        } else {
            A::ServiceUnavailable
        };
        Self {
            data,
            status,
            watchdog: wd.status,
            failure: wd.last_failure,
        }
    }

    pub fn reading(&self, label: &str, value: Option<f32>, unit: &'static str) -> Metric {
        let value = value.filter(|v| v.is_finite());
        let mut metric = if self.status == A::Available {
            Metric::number(label, value.map(|v| format!("{v:.2}")), unit, SIDECAR)
        } else {
            Metric::unavailable(label, SIDECAR, self.status, self.status.label())
        };
        if value.is_some() {
            metric.measured_at = self
                .data
                .as_ref()
                .map(|d| d.timestamp_ms)
                .filter(|&t| t > 0);
        }
        metric
    }

    pub fn package(&self) -> Metric {
        let data = self.data.as_ref().map(|d| &d.cpu);
        let mut metric = self.reading("CPU Package", data.and_then(|d| d.package_temp_c), "°C");
        if self.status == A::Available && metric.value.is_none() {
            let (status, reason) = package_reason(data.and_then(|d| d.package_temp_unavailable));
            metric.status = status;
            metric.reason = Some(reason.into());
        }
        metric
    }

    fn cpu(&self) -> Vec<Metric> {
        let data = self.data.as_ref().map(|d| &d.cpu);
        let mut metrics = vec![
            self.package(),
            self.reading(
                "Средняя частота ядер",
                data.and_then(|d| d.avg_clock_mhz),
                "MHz",
            ),
            self.reading("Мощность пакета", data.and_then(|d| d.power_watts), "Вт"),
            self.reading("Напряжение CPU", data.and_then(|d| d.voltage_v), "В"),
        ];
        if let Some(data) = data.filter(|d| !d.core_temps.is_empty()) {
            metrics.extend(data.core_temps.iter().take(96).map(|core| {
                self.reading(
                    &safe_text(&core.name).unwrap_or_else(|| "Датчик ядра".into()),
                    Some(core.temp_c),
                    "°C",
                )
            }));
        } else {
            metrics.push(self.reading("Температуры ядер", None, "°C"));
        }
        metrics
    }

    pub fn gpu(&self, gpu: Option<&GpuTelemetry>) -> Vec<Metric> {
        let mut metrics = [
            (
                "GPU Core Temperature",
                gpu.and_then(|d| d.core_temp_c),
                "°C",
            ),
            ("Hotspot", gpu.and_then(|d| d.hotspot_temp_c), "°C"),
            ("VRAM Temperature", gpu.and_then(|d| d.memory_temp_c), "°C"),
            ("Загрузка GPU", gpu.and_then(|d| d.load_percent), "%"),
            ("Частота ядра", gpu.and_then(|d| d.core_clock_mhz), "MHz"),
            (
                "Частота памяти",
                gpu.and_then(|d| d.memory_clock_mhz),
                "MHz",
            ),
            (
                "Потребляемая мощность",
                gpu.and_then(|d| d.power_watts),
                "Вт",
            ),
            (
                "Относительная мощность (канал Power Limit)",
                gpu.and_then(|d| d.power_limit_percent),
                "%",
            ),
            ("Вентилятор", gpu.and_then(|d| d.fan_rpm), "об/мин"),
            ("Скорость вентилятора", gpu.and_then(|d| d.fan_percent), "%"),
            (
                "Выделенная видеопамять используется",
                gpu.and_then(|d| d.vram_used_mb),
                "MiB",
            ),
            (
                "Общая память используется",
                gpu.and_then(|d| d.d3d_shared_mb),
                "MiB",
            ),
        ]
        .into_iter()
        .map(|(label, v, unit)| self.reading(label, v, unit))
        .collect::<Vec<_>>();
        if let Some(gpu) = gpu {
            metrics.extend(gpu.fans.iter().take(16).filter_map(|fan| {
                Some(self.reading(&safe_text(&fan.name)?, Some(fan.rpm), "об/мин"))
            }));
        } else if self.status == A::Available {
            for metric in &mut metrics {
                metric.reason =
                    Some("Нет однозначного соответствия с адаптером в Hardware Sidecar.".into());
            }
        }
        metrics
    }
}

fn package_reason(reason: Option<CpuPackageUnavailable>) -> (A, &'static str) {
    match reason {
        Some(CpuPackageUnavailable::PawnioNotInstalled) => (
            A::DriverMissing,
            "Sidecar не обнаружил установленный PawnIO.",
        ),
        Some(CpuPackageUnavailable::PawnioAccessDenied) => (
            A::AccessDenied,
            "PawnIO установлен, но Windows отказала sidecar с обычным токеном в доступе. Текущий CPU Package недоступен.",
        ),
        Some(CpuPackageUnavailable::PawnioBlocked) => (
            A::DriverBlocked,
            "Sidecar получил подтверждение блокировки PawnIO.",
        ),
        Some(CpuPackageUnavailable::PawnioDeviceUnavailable) => (
            A::ServiceUnavailable,
            "Sidecar не смог открыть устройство PawnIO.",
        ),
        Some(CpuPackageUnavailable::SensorNoReading) => (
            A::Unknown,
            "LibreHardwareMonitor не вернул значение именованного датчика CPU Package.",
        ),
        _ => (
            A::Unknown,
            "Достоверное значение именованного датчика CPU Package недоступно.",
        ),
    }
}

pub(super) fn collect(state: &AppState) -> Section {
    let start = Instant::now();
    let snap = Snapshot::read(state);
    let data = snap.data.as_ref();
    let mut devices = vec![
        Device::new(
            "Hardware Sidecar",
            vec![
                Metric::text(
                    "Watchdog",
                    Some(match snap.watchdog {
                        HwmonStatus::Ready => "Готов",
                        HwmonStatus::Restarting => "Перезапуск",
                        HwmonStatus::DriverBlocked => "Драйвер заблокирован",
                        HwmonStatus::Offline => "Офлайн",
                    }),
                    "AURORA · Watchdog",
                ),
                Metric::text(
                    "Версия Sidecar",
                    data.and_then(|d| d.sidecar_version.clone()),
                    SIDECAR,
                )
                .provider(snap.status),
                Metric::text(
                    "Версия LibreHardwareMonitor",
                    data.and_then(|d| d.libre_version.clone()),
                    SIDECAR,
                )
                .provider(snap.status),
                Metric::text(
                    "Последний зарегистрированный отказ",
                    snap.failure.as_ref().map(|f| {
                        let code = f.code.map(|v| format!(" · 0x{v:08X}")).unwrap_or_default();
                        format!("{} · {}{code}", f.stage, f.reason)
                    }),
                    "AURORA · Watchdog",
                ),
            ],
        ),
        Device::new(
            data.and_then(|d| safe_text(&d.cpu.name))
                .unwrap_or_else(|| "Процессор".into()),
            snap.cpu(),
        ),
    ];
    if let Some(data) = data {
        for gpu in data.gpus.iter().take(32) {
            devices.push(Device::new(
                safe_text(&gpu.name).unwrap_or_else(|| "GPU".into()),
                snap.gpu(Some(gpu)),
            ));
        }
        let mut board = data
            .motherboard_temps
            .iter()
            .take(32)
            .filter_map(|v| Some(snap.reading(&safe_text(&v.name)?, Some(v.temp_c), "°C")))
            .collect::<Vec<_>>();
        board.extend(
            data.system_fans
                .iter()
                .take(32)
                .filter_map(|v| Some(snap.reading(&safe_text(&v.name)?, Some(v.rpm), "об/мин"))),
        );
        if !board.is_empty() {
            devices.push(Device::new(
                safe_text(&data.motherboard_name).unwrap_or_else(|| "Материнская плата".into()),
                board,
            ));
        }
        for storage in data.storage_temps.iter().take(32) {
            devices.push(Device::new(
                safe_text(&storage.name).unwrap_or_else(|| "Накопитель".into()),
                vec![snap.reading("Температурный канал Sidecar", storage.temp_c, "°C")],
            ));
        }
    }
    if data.is_none_or(|d| d.gpus.is_empty()) {
        devices.push(Device::new(
            "Датчики GPU",
            vec![snap.reading("Каналы GPU", None, "°C")],
        ));
    }
    if data.is_none_or(|d| d.motherboard_temps.is_empty() && d.system_fans.is_empty()) {
        devices.push(Device::new(
            "Материнская плата",
            vec![
                snap.reading("Температуры платы", None, "°C"),
                snap.reading("Системные вентиляторы", None, "об/мин"),
            ],
        ));
    }
    if data.is_none_or(|d| d.storage_temps.is_empty()) {
        devices.push(Device::new(
            "Датчики накопителей",
            vec![snap.reading("Температурные каналы Sidecar", None, "°C")],
        ));
    }
    let partial = snap.status != A::Available || data.is_some_and(|sample| sample.partial);
    let mut section = Section::new(Area::Sensors, devices, partial);
    section.timings.push(Timing {
        source: SIDECAR,
        status: snap.status,
        duration_ms: start.elapsed().as_millis() as u64,
    });
    let package = snap.package();
    if package.status == A::AccessDenied {
        section.findings.push(Finding {
            title: "Доступ к измерению CPU Package ограничен".into(), category: "Датчики",
            status: Severity::Unavailable, source: SIDECAR, evidence: "Sidecar зарегистрировал отказ в доступе PawnIO.".into(),
            explanation: "Обычный токен не предоставляет доступ к каналу CPU Package в текущей конфигурации.",
            confidence: "Высокая", limitations: "Состояние остальных датчиков определяется отдельно.",
            recommendation: "Проверьте каналы температур ядер, если они доступны.",
        });
    }
    section
}

fn base_clock() -> Option<u32> {
    #[cfg(target_arch = "x86_64")]
    {
        use std::arch::x86_64::__cpuid;
        if __cpuid(0).eax >= 0x16 {
            let mhz = __cpuid(0x16).eax & 0xffff;
            return (mhz != 0).then_some(mhz);
        }
    }
    None
}

pub fn cpu(base: &Base, state: &AppState) -> Section {
    let snap = Snapshot::read(state);
    let status = base.wmi.status("cpu");
    let processors = base.wmi.rows("cpu");
    let mut devices: Vec<_> = processors
        .iter()
        .map(|row| {
            Device::new(
                string(row, "Name").unwrap_or_else(|| "Процессор".into()),
                vec![
                    Metric::text("Производитель", string(row, "Manufacturer"), CPU),
                    Metric::text(
                        "Архитектура",
                        match uint(row, "Architecture") {
                            Some(0) => Some("x86"),
                            Some(5) => Some("ARM"),
                            Some(6) => Some("IA64"),
                            Some(9) => Some("x86-64"),
                            Some(12) => Some("ARM64"),
                            _ => None,
                        },
                        CPU,
                    ),
                    Metric::number(
                        "Физические ядра",
                        positive(row, "NumberOfCores"),
                        "ядер",
                        CPU,
                    ),
                    Metric::number(
                        "Логические процессоры",
                        positive(row, "NumberOfLogicalProcessors"),
                        "потоков",
                        CPU,
                    ),
                    Metric::number("L2", positive(row, "L2CacheSize"), "KiB", CPU),
                    Metric::number("L3", positive(row, "L3CacheSize"), "KiB", CPU),
                    Metric::number(
                        "Максимальная частота по Windows",
                        positive(row, "MaxClockSpeed"),
                        "MHz",
                        CPU,
                    ),
                    base.virtualization(
                        row,
                        "Расширения аппаратной виртуализации",
                        "VMMonitorModeExtensions",
                    ),
                    base.virtualization(
                        row,
                        "Виртуализация в firmware",
                        "VirtualizationFirmwareEnabled",
                    ),
                    base.virtualization(
                        row,
                        "Второй уровень трансляции адресов",
                        "SecondLevelAddressTranslationExtensions",
                    ),
                ],
            )
        })
        .collect();
    if devices.is_empty() {
        devices.push(Device::new(
            "Процессор Windows",
            vec![Metric::text("Данные", None::<String>, CPU).provider(status)],
        ));
    }
    let load = state
        .history_buffer
        .read()
        .ok()
        .and_then(|points| {
            points
                .back()
                .and_then(|point| Some((point.cpu_usage?, point.timestamp.saturating_mul(1000))))
        })
        .filter(|(load, at)| {
            load.is_finite()
                && now().saturating_sub(*at) <= Duration::from_secs(8).as_millis() as u64
        });
    let mut reading = Metric::number(
        "Суммарная загрузка",
        load.map(|p| format!("{:.1}", p.0)),
        "%",
        "Windows · системная телеметрия AURORA",
    );
    reading.measured_at = load.map(|p| p.1);
    let instructions = native::instruction_sets();
    devices.push(Device::new(
        "Возможности CPU в текущей среде",
        vec![
            core_classes(),
            Metric::number(
                "Базовая частота CPUID",
                base_clock(),
                "MHz",
                "CPUID · лист 16h",
            ),
            Metric::text(
                "Наборы инструкций",
                (!instructions.is_empty()).then(|| instructions.join(", ")),
                "Windows · CPU/OS feature detection",
            ),
            reading,
        ],
    ));
    let mut metrics = snap.cpu();
    for (label, reason) in [
        (
            "Температурный троттлинг",
            "Подтверждённый флаг троттлинга отсутствует. Частота зависит от нагрузки и энергосбережения.",
        ),
        (
            "Срабатывание ограничения мощности",
            "Sidecar не предоставляет статус срабатывания лимитов CPU.",
        ),
    ] {
        metrics.push(Metric::unavailable(label, SIDECAR, A::Unsupported, reason));
    }
    devices.push(Device::new(
        snap.data
            .as_ref()
            .and_then(|d| safe_text(&d.cpu.name))
            .unwrap_or_else(|| "Датчики CPU".into()),
        metrics,
    ));
    Section::new(
        Area::Cpu,
        devices,
        status != A::Available
            || snap.status != A::Available
            || snap.data.as_ref().is_some_and(|sample| sample.partial),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn access_denied_is_not_a_numeric_value() {
        assert_eq!(
            package_reason(Some(CpuPackageUnavailable::PawnioAccessDenied)).0,
            A::AccessDenied
        );
        assert_eq!(
            package_reason(Some(CpuPackageUnavailable::PawnioNotInstalled)).0,
            A::DriverMissing
        );
        let snap = Snapshot {
            data: Some(HardwareTelemetry {
                timestamp_ms: 42,
                ..Default::default()
            }),
            status: A::Stale,
            watchdog: HwmonStatus::Ready,
            failure: None,
        };
        let metric = snap.reading("Core", Some(40.0), "°C");
        assert_eq!(metric.status, A::Stale);
        assert_eq!(metric.value, None);
        assert_eq!(metric.measured_at, Some(42));
    }
}
