use super::{
    Area, Section,
    contracts::{Availability, Device, Metric, Timing},
    native::{self, Boot, Tpm},
    providers::{self, Readings, flag, string, uint},
    smbios::{self, FirmwareInventory, SMBIOS},
};
use crate::{
    AppState,
    aurora_core::{
        contracts::{Error, now},
        operations::Ticket,
    },
};
use serde_json::Value;
use std::time::Instant;

pub(super) const OS: &str = "CIM · Win32_OperatingSystem";
pub(super) const CPU: &str = "CIM · Win32_Processor";
pub(super) const HOST: &str = "CIM · Win32_ComputerSystem";
pub(super) const DISK: &str = "CIM · MSFT_Disk";
pub(super) const GPU: &str = "CIM · Win32_VideoController";
const MEMORY_OS: &str = "Windows · системная память sysinfo";

pub(super) struct Base {
    pub at: u64,
    pub wmi: Readings,
    pub firmware: Option<FirmwareInventory>,
    pub boot: Boot,
    pub tpm: Tpm,
    pub timings: Vec<Timing>,
}

impl Base {
    pub fn load(ticket: &Ticket) -> Result<Self, Error> {
        let started = Instant::now();
        let firmware = smbios::read();
        let boot = native::boot();
        let tpm = native::tpm();
        let mut timings = vec![Timing {
            source: SMBIOS,
            duration_ms: started.elapsed().as_millis() as u64,
            status: if firmware.is_some() {
                Availability::Available
            } else {
                Availability::Unknown
            },
        }];
        let wmi = providers::powershell(providers::BASIC_SCRIPT, ticket, 11, None)?;
        timings.extend(
            [
                ("os", OS),
                ("cpu", CPU),
                ("hypervisor", HOST),
                ("gpu", GPU),
                ("disks", DISK),
            ]
            .into_iter()
            .map(|(key, source)| wmi.timing(key, source)),
        );
        Ok(Self {
            at: now(),
            wmi,
            firmware,
            boot,
            tpm,
            timings,
        })
    }

    pub fn virtualization(&self, row: &Value, label: &str, field: &str) -> Metric {
        let reported = flag(row, field);
        if reported == Some(false)
            && flag(self.wmi.first("hypervisor"), "HypervisorPresent") == Some(true)
        {
            return Metric::unavailable(
                label,
                CPU,
                Availability::Unknown,
                "Гипервизор уже обнаружен Windows. Отрицательный флаг CIM в этой среде не позволяет судить о настройках firmware или возможностях процессора.",
            );
        }
        Metric::flag(label, reported, CPU).provider(self.wmi.status("cpu"))
    }

    pub fn partially_available(&self) -> bool {
        self.firmware.as_ref().is_none_or(|f| f.partial)
            || self
                .timings
                .iter()
                .any(|t| t.status != Availability::Available)
            || self.wmi.rows("gpu").len() > 32
            || self.wmi.rows("disks").len() > 64
    }

    fn installed_bytes(&self) -> Option<u64> {
        let info = self.firmware.as_ref()?;
        (!info.ram.is_empty() && !info.partial)
            .then(|| {
                info.ram
                    .iter()
                    .try_fold(0_u64, |sum, module| sum.checked_add(module.bytes?))
            })
            .flatten()
    }

    fn system_ram(state: &AppState) -> (Option<u64>, Option<u64>) {
        state.sys.lock().ok().map_or((None, None), |mut sys| {
            sys.refresh_memory();
            let total = sys.total_memory();
            let used = sys.used_memory();
            if total > 0 && used <= total {
                (Some(total), Some(used))
            } else {
                (None, None)
            }
        })
    }

    pub fn overview(&self, state: &AppState) -> Section {
        let (visible, _) = Self::system_ram(state);
        let os = self.wmi.first("os");
        let bios = self.firmware.as_ref().map(|f| &f.bios);
        let board = self.firmware.as_ref().map(|f| &f.board);
        let boot = Metric::text("Режим загрузки", self.boot.label(), native::FIRMWARE);
        let mut cpu = Vec::new();
        for processor in self.wmi.rows("cpu") {
            let model = string(processor, "Name");
            cpu.push(Device::new(
                model.clone().unwrap_or_else(|| "Процессор".into()),
                vec![
                    Metric::text("Модель", model, CPU),
                    Metric::number(
                        "Физические ядра",
                        positive(processor, "NumberOfCores"),
                        "ядер",
                        CPU,
                    ),
                    Metric::number(
                        "Логические процессоры",
                        positive(processor, "NumberOfLogicalProcessors"),
                        "потоков",
                        CPU,
                    ),
                    core_classes(),
                ],
            ));
        }
        if cpu.is_empty() {
            cpu.push(Device::new(
                "Процессор",
                vec![absent("Модель и ядра", CPU, self.wmi.status("cpu"))],
            ));
        }
        let mut devices = vec![
            Device::new(
                "Платформа",
                vec![
                    Metric::text("Windows", string(os, "Caption"), OS)
                        .provider(self.wmi.status("os")),
                    Metric::text("Версия", string(os, "Version"), OS)
                        .provider(self.wmi.status("os")),
                    Metric::text("Сборка", string(os, "BuildNumber"), OS)
                        .provider(self.wmi.status("os")),
                    Metric::text("Архитектура ОС", string(os, "OSArchitecture"), OS)
                        .provider(self.wmi.status("os")),
                    Metric::number(
                        "Время работы",
                        Some(sysinfo::System::uptime()),
                        "с",
                        "Windows · sysinfo System::uptime",
                    ),
                    Metric::text(
                        "Материнская плата",
                        board.and_then(|b| b.model.clone()),
                        SMBIOS,
                    ),
                    Metric::text(
                        "Производитель платы",
                        board.and_then(|b| b.manufacturer.clone()),
                        SMBIOS,
                    ),
                    Metric::text("Версия BIOS", bios.and_then(|b| b.version.clone()), SMBIOS),
                    Metric::text("Дата BIOS", bios.and_then(|b| b.date.clone()), SMBIOS),
                    boot,
                    Metric::flag(
                        "Гипервизор обнаружен Windows",
                        flag(self.wmi.first("hypervisor"), "HypervisorPresent"),
                        HOST,
                    )
                    .provider(self.wmi.status("hypervisor")),
                ],
            ),
            Device::new(
                "Оперативная память",
                vec![
                    Metric::number("Установлено", self.installed_bytes(), "Б", SMBIOS),
                    Metric::number("Доступно Windows", visible, "Б", MEMORY_OS),
                    Metric::number(
                        "Установлено модулей",
                        self.firmware
                            .as_ref()
                            .map(|f| f.ram.len())
                            .filter(|&n| n > 0),
                        "модулей",
                        SMBIOS,
                    ),
                ],
            ),
            Device::new(
                "Графические адаптеры",
                overview_names(&self.wmi, "gpu", "Name", GPU, 32),
            ),
            Device::new(
                "Накопители Windows",
                if self.wmi.rows("disks").is_empty() {
                    vec![absent("Список устройств", DISK, self.wmi.status("disks"))]
                } else {
                    self.wmi
                        .rows("disks")
                        .iter()
                        .take(64)
                        .map(|row| {
                            let description = string(row, "FriendlyName").map(|name| {
                                match allocation_mode(row) {
                                    Some(kind) => format!("{name} · {kind}"),
                                    None => format!("{name} · интерфейс Н/Д"),
                                }
                            });
                            Metric::text("Устройство", description, DISK)
                        })
                        .collect()
                },
            ),
        ];
        devices.splice(1..1, cpu);
        let mut result = Section::new(Area::Overview, devices, self.partially_available());
        result.timings = self.timings.clone();
        result
    }

    pub fn firmware(&self, secure: Metric) -> Section {
        let Some(info) = self.firmware.as_ref() else {
            return Section::new(
                Area::Firmware,
                vec![
                    Device::new(
                        "BIOS и материнская плата",
                        vec![absent("Таблица SMBIOS", SMBIOS, Availability::Unknown)],
                    ),
                    Device::new(
                        "Текущая загрузка",
                        vec![
                            Metric::text("Режим", self.boot.label(), native::FIRMWARE),
                            secure,
                            tpm_metric(self.tpm),
                        ],
                    ),
                ],
                true,
            );
        };
        let mut section = Section::new(
            Area::Firmware,
            vec![
                Device::new(
                    "BIOS и материнская плата",
                    vec![
                        Metric::text("Производитель BIOS", info.bios.vendor.clone(), SMBIOS),
                        Metric::text("Версия BIOS", info.bios.version.clone(), SMBIOS),
                        Metric::text("Дата выпуска", info.bios.date.clone(), SMBIOS),
                        Metric::text(
                            "Производитель платы",
                            info.board.manufacturer.clone(),
                            SMBIOS,
                        ),
                        Metric::text("Модель платы", info.board.model.clone(), SMBIOS),
                        Metric::text("Ревизия платы", info.board.revision.clone(), SMBIOS),
                        Metric::text(
                            "Версия таблицы SMBIOS",
                            Some(format!("{}.{}", info.version.0, info.version.1)),
                            SMBIOS,
                        ),
                    ],
                ),
                Device::new(
                    "Загрузка и возможности",
                    vec![
                        Metric::text("Режим загрузки", self.boot.label(), native::FIRMWARE),
                        secure,
                        tpm_metric(self.tpm),
                        self.virtualization(
                            self.wmi.first("cpu"),
                            "Виртуализация в firmware",
                            "VirtualizationFirmwareEnabled",
                        ),
                        Metric::flag(
                            "Гипервизор обнаружен Windows",
                            flag(self.wmi.first("hypervisor"), "HypervisorPresent"),
                            HOST,
                        )
                        .provider(self.wmi.status("hypervisor")),
                        Metric::unavailable(
                            "Активный режим каналов памяти",
                            SMBIOS,
                            Availability::Unsupported,
                            "SMBIOS описывает модули и слоты. Активный режим контроллера требует отдельного источника.",
                        ),
                        Metric::unavailable(
                            "Resizable BAR",
                            "BIOS / GPU",
                            Availability::Unsupported,
                            "Фактическое состояние требует источника драйвера конкретного GPU. См. раздел графики.",
                        ),
                    ],
                ),
            ],
            info.partial,
        );
        section.timings = self
            .timings
            .iter()
            .filter(|t| t.source == SMBIOS)
            .copied()
            .collect();
        section
    }

    pub fn memory(&self, state: &AppState) -> Section {
        let (visible, used) = Self::system_ram(state);
        let resident = self.firmware.as_ref();
        let mut cards = vec![Device::new(
            "Память Windows",
            vec![
                Metric::number("Установлено", self.installed_bytes(), "Б", SMBIOS),
                Metric::number("Доступно Windows", visible, "Б", MEMORY_OS),
                Metric::number("Используется", used, "Б", MEMORY_OS),
                Metric::number(
                    "Модулей",
                    resident.map(|f| f.ram.len()).filter(|&n| n > 0),
                    "модулей",
                    SMBIOS,
                ),
                Metric::number(
                    "Позиции массива памяти",
                    resident.and_then(|f| f.slots),
                    "позиций",
                    SMBIOS,
                ),
                Metric::text(
                    "Коррекция ошибок массива",
                    resident.and_then(|f| ecc(&f.correction)),
                    SMBIOS,
                ),
                Metric::unavailable(
                    "Текущий режим каналов",
                    SMBIOS,
                    Availability::Unsupported,
                    "Количество модулей и названия банков не описывают активные каналы.",
                ),
                Metric::unavailable(
                    "Поддержка и профили XMP / EXPO",
                    "SMBIOS",
                    Availability::Unsupported,
                    "Доступный источник не сообщает список профилей SPD для этого устройства.",
                ),
                Metric::unavailable(
                    "Активный профиль XMP / EXPO",
                    "SMBIOS",
                    Availability::Unsupported,
                    "Настроенная скорость не идентифицирует профиль. Прямого источника текущего профиля нет.",
                ),
            ],
        )];
        let mut ids = std::collections::HashMap::new();
        if let Some(info) = resident {
            for id in info.ram.iter().filter_map(|module| module.comparison_id()) {
                *ids.entry(id).or_insert(0) += 1;
            }
            for (i, module) in info.ram.iter().enumerate() {
                let mut card = Device::new(
                    module
                        .slot
                        .clone()
                        .unwrap_or_else(|| format!("Модуль {}", i + 1)),
                    vec![
                        Metric::number("Ёмкость", module.bytes, "Б", SMBIOS),
                        Metric::text("Тип", module.kind, SMBIOS),
                        Metric::text("Производитель", module.manufacturer.clone(), SMBIOS),
                        Metric::text("Part Number", module.part.clone(), SMBIOS),
                        Metric::text("Слот", module.slot.clone(), SMBIOS),
                        Metric::text("Банк SMBIOS", module.bank.clone(), SMBIOS),
                        Metric::number("Ранги", module.ranks, "рангов", SMBIOS),
                        Metric::number("Заявленная скорость", module.speed, "MT/s", SMBIOS),
                        Metric::number("Настроенная скорость", module.configured, "MT/s", SMBIOS),
                    ],
                );
                card.comparison_id = module.comparison_id().filter(|id| ids.get(id) == Some(&1));
                cards.push(card);
            }
        }
        let mut section = Section::new(
            Area::Memory,
            cards,
            resident.is_none_or(|f| f.partial || f.ram.is_empty())
                || ids.values().any(|&count| count != 1)
                || resident.is_some_and(|f| ids.len() != f.ram.len()),
        );
        section.timings = self
            .timings
            .iter()
            .filter(|t| t.source == SMBIOS)
            .copied()
            .collect();
        section
    }
}

pub(super) fn positive(row: &Value, key: &str) -> Option<u64> {
    uint(row, key).filter(|&n| n > 0)
}

pub(super) fn absent(label: &str, source: &'static str, status: Availability) -> Metric {
    Metric::text(label, None::<String>, source).provider(status)
}

pub(super) fn overview_names(
    wmi: &Readings,
    key: &str,
    label: &str,
    source: &'static str,
    cap: usize,
) -> Vec<Metric> {
    if wmi.rows(key).is_empty() {
        return vec![absent("Список устройств", source, wmi.status(key))];
    }
    wmi.rows(key)
        .iter()
        .take(cap)
        .map(|row| Metric::text("Устройство", string(row, label), source))
        .collect()
}

pub(super) fn allocation_mode(row: &Value) -> Option<&'static str> {
    match uint(row, "BusType")? {
        0 => None,
        1 => Some("SCSI"),
        2 => Some("ATAPI"),
        3 => Some("ATA"),
        4 => Some("IEEE 1394"),
        6 => Some("Fibre Channel"),
        7 => Some("USB"),
        8 => Some("RAID"),
        9 => Some("iSCSI"),
        10 => Some("SAS"),
        11 => Some("SATA"),
        12 => Some("SD"),
        13 => Some("MMC"),
        14 => Some("Виртуальный"),
        15 => Some("Файловый виртуальный"),
        16 => Some("Storage Spaces"),
        17 => Some("NVMe"),
        18 => Some("SCM"),
        19 => Some("UFS"),
        _ => None,
    }
}

fn ecc(values: &[u8]) -> Option<&'static str> {
    let first = *values.first()?;
    if !values.iter().all(|&n| n == first) {
        return Some("Разные массивы сообщают разные режимы");
    }
    match first {
        3 => Some("Нет коррекции по SMBIOS"),
        4 => Some("Чётность"),
        5 => Some("Single-bit ECC"),
        6 => Some("Multi-bit ECC"),
        7 => Some("CRC"),
        _ => None,
    }
}

pub(super) fn tpm_metric(tpm: Tpm) -> Metric {
    match tpm {
        Tpm::Version(v) => Metric::text("TPM", Some(format!("Обнаружен · {v}")), native::TPM),
        Tpm::NotPresent => Metric::text(
            "TPM",
            Some("TBS не обнаружила совместимый TPM"),
            native::TPM,
        ),
        Tpm::Unknown(code) => Metric::unavailable(
            "TPM",
            native::TPM,
            Availability::Unknown,
            &format!("Версия недоступна · TBS 0x{code:08X}."),
        ),
    }
}

pub(super) fn core_classes() -> Metric {
    let classes = native::efficiency().map(|classes| {
        if native::intel_hybrid() && classes.len() == 2 {
            let mut counts = classes.values().copied();
            let e = counts.next().unwrap_or(0);
            let p = counts.next().unwrap_or(0);
            return format!("{p} P-ядер · {e} E-ядер по классам Windows");
        }
        classes
            .into_iter()
            .map(|(class, cores)| format!("класс {class} · {cores}"))
            .collect::<Vec<_>>()
            .join(", ")
    });
    Metric::text("Классы физических ядер", classes, native::EFFICIENCY)
}
