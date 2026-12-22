use super::Area;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Deserialize, Serialize, Eq, PartialEq, Ord, PartialOrd)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Mode {
    Quick,
    Full,
    Custom,
}

macro_rules! checks {
    ($($id:ident => ($title:literal, $cat:literal, $source:literal, $quick:literal, $limit:literal, $area:expr, $depends:expr)),+ $(,)?) => {
        #[derive(Clone, Copy, Debug, Deserialize, Serialize, Eq, PartialEq, Ord, PartialOrd)]
        #[serde(rename_all = "snake_case")]
        pub(crate) enum Check { $($id),+ }

        pub(super) const REGISTRY: &[Descriptor] = &[$(Descriptor {
            id: Check::$id, title: $title, category: $cat, source: $source, quick: $quick,
            timeout_secs: $limit, hardware: $area, dependencies: $depends,
            permission: "Обычный токен Windows. Системные политики могут ограничить чтение.",
            rule_version: 1,
        }),+];
    }
}

#[derive(Serialize)]
pub(crate) struct Descriptor {
    pub id: Check,
    pub title: &'static str,
    pub category: &'static str,
    pub source: &'static str,
    pub quick: bool,
    pub timeout_secs: u64,
    #[serde(skip)]
    pub hardware: Option<Area>,
    pub dependencies: &'static [Check],
    pub permission: &'static str,
    pub rule_version: u32,
}

checks! {
    Hardware => ("Аппаратная конфигурация", "Оборудование", "SMBIOS и CIM", true, 12, Some(Area::Overview), &[]),
    Firmware => ("BIOS, UEFI, Secure Boot и TPM", "Оборудование", "SMBIOS, GetFirmwareType, TBS, Windows Secure Boot", true, 12, Some(Area::Firmware), &[]),
    Cpu => ("Процессор и инструкции", "Оборудование", "CIM, CPUID и Hardware Sidecar", false, 12, Some(Area::Cpu), &[]),
    Memory => ("Модули памяти", "Оборудование", "SMBIOS и Windows", false, 12, Some(Area::Memory), &[]),
    Graphics => ("Графика и PCIe", "Оборудование", "DXGI, D3D11, NVIDIA и Hardware Sidecar", false, 21, Some(Area::Graphics), &[]),
    Sensors => ("Доступность датчиков и Sidecar", "Оборудование", "Существующий Hardware Sidecar и Watchdog", true, 2, Some(Area::Sensors), &[]),
    Load => ("Текущая нагрузка CPU и RAM", "Ресурсы", "Системные измерения AURORA и sysinfo", true, 2, None, &[]),
    Volumes => ("Свободное пространство томов", "Накопители", "sysinfo · локальные тома", true, 5, None, &[]),
    Smart => ("SMART и температура накопителей", "Накопители", "Storage Health · MSFT_Disk и NVMe SMART", true, 24, Some(Area::Storage), &[]),
    StorageIndex => ("Индекс Storage и дубликаты", "Накопители", "Кеш Storage Intelligence", false, 2, None, &[]),
    PlatformSecurity => ("HVCI и VBS", "Защита", "Win32_DeviceGuard", true, 5, None, &[]),
    Security => ("Конфигурация защиты Windows", "Защита", "Windows Security Configuration", false, 27, Some(Area::Security), &[]),
    Drivers => ("Устройства и драйверы", "Windows", "CIM PnP Entity и SignedDriver", true, 15, Some(Area::Drivers), &[]),
    Processes => ("Покрытие и фоновая нагрузка процессов", "Ресурсы", "Последняя локальная запись Process Intelligence", false, 7, None, &[]),
    Services => ("Основное состояние служб", "Windows", "Service Control Manager · Services Manager", true, 8, None, &[]),
    Applications => ("Приложения и зарегистрированные файлы", "Windows", "Кеш App Manager и App Inspector", false, 3, None, &[]),
    Startup => ("Покрытие автозагрузки", "Windows", "Снимок Startup Manager", false, 2, None, &[]),
    Cleanup => ("Ранее выполненный Cleanup Preview", "Windows", "Кеш Cleanup Center", false, 2, None, &[]),
    Network => ("Локальная сеть", "Сеть", "IP Helper и Network Intelligence", true, 5, None, &[]),
    ExternalNetwork => ("Внешние DNS, TCP и TLS", "Сеть", "Network Diagnostics · системный DNS, TCP и TLS к контрольным узлам", false, 26, None, &[Check::Network]),
    Events => ("Системные события за последние сутки", "Windows", "Windows Event Log · System, Application, Code Integrity", false, 11, None, &[]),
    Aurora => ("Операции, History и настройки AURORA", "AURORA", "Core, настройки и состояние кешей", true, 3, None, &[]),
}

impl Check {
    pub fn descriptor(self) -> &'static Descriptor {
        REGISTRY
            .iter()
            .find(|check| check.id == self)
            .expect("registered check")
    }
    pub fn route(self) -> &'static str {
        match self {
            Self::Volumes | Self::Smart | Self::StorageIndex => "storage",
            Self::Processes | Self::Load => "processes",
            Self::Services => "services",
            Self::Applications => "apps",
            Self::Startup => "startup",
            Self::Cleanup => "cleanup",
            Self::Network | Self::ExternalNetwork => "network",
            Self::Aurora => "history",
            _ => "diagnostics",
        }
    }
}

pub(super) fn plan(mode: Mode, selected: &[Check], external: bool) -> Option<Vec<Check>> {
    if (mode == Mode::Custom && (selected.is_empty() || selected.len() > REGISTRY.len()))
        || (mode != Mode::Custom && !selected.is_empty())
        || (mode == Mode::Quick && external)
        || (!external && selected.contains(&Check::ExternalNetwork))
    {
        return None;
    }
    let mut requested: std::collections::BTreeSet<_> = REGISTRY
        .iter()
        .filter(|item| match mode {
            Mode::Quick => item.quick,
            Mode::Full => item.id != Check::ExternalNetwork || external,
            Mode::Custom => {
                selected.contains(&item.id) && (item.id != Check::ExternalNetwork || external)
            }
        })
        .map(|d| d.id)
        .collect();
    loop {
        let dependencies: Vec<_> = requested
            .iter()
            .flat_map(|id| id.descriptor().dependencies)
            .copied()
            .collect();
        let size = requested.len();
        requested.extend(dependencies);
        if requested.len() == size {
            break;
        }
    }
    Some(
        REGISTRY
            .iter()
            .map(|d| d.id)
            .filter(|id| requested.contains(id))
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn presets_respect_explicit_external_selection() {
        assert!(
            !plan(Mode::Quick, &[], false)
                .unwrap()
                .contains(&Check::Events)
        );
        assert!(
            !plan(Mode::Full, &[], false)
                .unwrap()
                .contains(&Check::ExternalNetwork)
        );
        assert!(plan(Mode::Custom, &[Check::ExternalNetwork], false).is_none());
        assert_eq!(
            plan(Mode::Custom, &[Check::ExternalNetwork], true).unwrap(),
            [Check::Network, Check::ExternalNetwork]
        );
    }
}
