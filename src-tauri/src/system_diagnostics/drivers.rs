use super::{
    Area, Section,
    contracts::{Availability, Device, Finding, Metric, Severity},
    providers::{self, flag, string, uint},
};
use crate::aurora_core::{contracts::Error, operations::Ticket};
use serde::Serialize;
use std::collections::HashMap;

const DEVICES: &str = "CIM · Win32_PnPEntity";
const DRIVERS: &str = "CIM · Win32_PnPSignedDriver";
const IDS: &str = "PnP · DEVPKEY_Device_HardwareIds";
const MAX: usize = 2048;
const PAGE: usize = 36;

#[derive(Clone, Serialize)]
pub(super) struct Row {
    index: usize,
    name: String,
    class: Option<String>,
    category: &'static str,
    manufacturer: Option<String>,
    version: Option<String>,
    date: Option<String>,
    provider: Option<String>,
    signer: Option<String>,
    signed: Option<bool>,
    code: Option<u64>,
}

pub(super) struct Inventory {
    pub revision: String,
    rows: Vec<Row>,
    ids: Vec<String>,
}

#[derive(Serialize)]
pub(crate) struct Page {
    revision: String,
    rows: Vec<Row>,
    total: usize,
    page: usize,
    per_page: usize,
}

pub(super) fn category(class: Option<&str>) -> &'static str {
    match class.map(str::to_ascii_lowercase).as_deref() {
        Some("display") => "gpu",
        Some("system" | "processor" | "firmware") => "chipset",
        Some("net") => "network",
        Some("diskdrive" | "scsiadapter" | "hdc" | "volume" | "storage" | "cdrom") => "storage",
        Some("media" | "audioendpoint" | "audioprocessingobject") => "audio",
        Some("usb" | "usbdevice") => "usb",
        Some("bluetooth") => "bluetooth",
        _ => "other",
    }
}

impl Inventory {
    pub fn page(&self, requested: usize, filter: Option<&str>, query: &str) -> Page {
        let query = query.trim().to_lowercase();
        let hits: Vec<_> = self
            .rows
            .iter()
            .filter(|row| filter.is_none_or(|cat| cat == row.category))
            .filter(|row| {
                query.is_empty()
                    || [
                        &Some(row.name.clone()),
                        &row.class,
                        &row.manufacturer,
                        &row.version,
                        &row.provider,
                    ]
                    .into_iter()
                    .flatten()
                    .any(|s| s.to_lowercase().contains(&query))
            })
            .collect();
        let page = requested.min(hits.len().saturating_sub(1) / PAGE);
        Page {
            revision: self.revision.clone(),
            total: hits.len(),
            page,
            per_page: PAGE,
            rows: hits
                .into_iter()
                .skip(page * PAGE)
                .take(PAGE)
                .cloned()
                .collect(),
        }
    }

    #[cfg(all(test, windows))]
    pub fn first_index(&self) -> Option<usize> {
        self.rows
            .iter()
            .find(|row| row.category == "gpu")
            .or_else(|| self.rows.first())
            .map(|row| row.index)
    }

    pub(super) fn diagnostic_codes(&self) -> (usize, usize, usize) {
        (
            self.rows.iter().filter(|r| r.code == Some(22)).count(),
            self.rows.iter().filter(|r| r.code == Some(28)).count(),
            self.rows.iter().filter(|r| r.code.is_none()).count(),
        )
    }

    pub fn id(&self, revision: &str, index: usize) -> Option<&str> {
        (revision == self.revision)
            .then(|| self.ids.get(index).map(String::as_str))
            .flatten()
    }
}

fn pnp_key(s: &str) -> Option<String> {
    (!s.is_empty()
        && s.len() <= 512
        && !s.chars().any(|c| c.is_control() || matches!(c, '*' | '?')))
    .then(|| s.to_ascii_uppercase())
}

pub fn collect(ticket: &Ticket) -> Result<(Section, Inventory), Error> {
    let data = providers::powershell(providers::DRIVERS_SCRIPT, ticket, 14, None)?;
    let mut signatures = HashMap::new();
    for signature in data.rows("drivers").iter().take(MAX) {
        if let Some(key) = signature
            .get("DeviceID")
            .and_then(|v| v.as_str())
            .and_then(pnp_key)
        {
            signatures
                .entry(key)
                .and_modify(|value| *value = None)
                .or_insert(Some(signature));
        }
    }
    let mut inventory = Inventory {
        revision: ticket.id().to_owned(),
        rows: Vec::new(),
        ids: Vec::new(),
    };
    let mut faults = 0;
    let mut missing = 0;
    let mut no_driver_info = 0;
    for device in data.rows("devices").iter().take(MAX) {
        let Some(id) = device
            .get("PNPDeviceID")
            .and_then(|v| v.as_str())
            .and_then(pnp_key)
        else {
            continue;
        };
        let driver = signatures.get(&id).copied().flatten();
        let class = string(device, "PNPClass");
        let code = uint(device, "ConfigManagerErrorCode");
        faults += usize::from(code.is_some_and(|n| n != 0));
        missing += usize::from(code == Some(28));
        no_driver_info += usize::from(driver.is_none());
        let name = string(device, "Name").unwrap_or_else(|| "Устройство без имени".into());
        inventory.rows.push(Row {
            index: inventory.ids.len(),
            name,
            category: category(class.as_deref()),
            class,
            manufacturer: string(device, "Manufacturer"),
            version: driver.and_then(|d| string(d, "DriverVersion")),
            date: driver.and_then(|d| string(d, "Date")),
            provider: driver.and_then(|d| string(d, "DriverProviderName")),
            signer: driver.and_then(|d| string(d, "Signer")),
            signed: driver.and_then(|d| flag(d, "IsSigned")),
            code,
        });
        inventory.ids.push(id);
    }
    inventory
        .rows
        .sort_by_cached_key(|row| row.name.to_lowercase());
    let count = inventory.rows.len();
    let capped = data.rows("devices").len() > MAX || data.rows("drivers").len() > MAX;
    let mut section = Section::new(
        Area::Drivers,
        vec![Device::new(
            "Инвентаризация устройств",
            vec![
                Metric::number(
                    "Обнаружено",
                    (data.status("devices") == Availability::Available).then_some(count),
                    "устройств",
                    DEVICES,
                )
                .provider(data.status("devices")),
                Metric::number(
                    "С кодом ошибки",
                    (count > 0).then_some(faults),
                    "устройств",
                    DEVICES,
                ),
                Metric::number(
                    "Драйвер не установлен (код 28)",
                    (count > 0).then_some(missing),
                    "устройств",
                    DEVICES,
                ),
                Metric::number(
                    "Нет однозначных сведений о драйвере",
                    (count > 0).then_some(no_driver_info),
                    "устройств",
                    DRIVERS,
                ),
            ],
        )],
        capped
            || data.status("devices") != Availability::Available
            || data.status("drivers") != Availability::Available,
    );
    section.timings = vec![
        data.timing("devices", DEVICES),
        data.timing("drivers", DRIVERS),
    ];
    if faults > 0 {
        section.findings.push(Finding {
            title: "Windows сообщила коды ошибок устройств".into(), category: "Драйверы", status: Severity::Warning,
            source: DEVICES, evidence: format!("Ошибок: {faults}. Из них код 28: {missing}."),
            explanation: "Коды отражают состояние Config Manager для устройств из текущей выборки.", confidence: "Высокая",
            limitations: "Наличие кода не определяет его причину. Часть устройств может быть недоступна.",
            recommendation: "Откройте свойства соответствующего устройства в Диспетчере устройств.",
        });
    }
    Ok((section, inventory))
}

pub(super) fn read_ids(id: &str, ticket: &Ticket) -> Result<Device, Error> {
    let data = providers::powershell(include_str!("hardware_ids.ps1"), ticket, 7, Some(id))?;
    let mut metrics: Vec<_> = data
        .rows("hardware_ids")
        .iter()
        .take(32)
        .filter_map(|v| v.as_str())
        .filter(|s| s.len() <= 512)
        .map(|s| Metric::text("Hardware ID", Some(s), IDS).local_only())
        .collect();
    if metrics.is_empty() {
        metrics.push(
            Metric::text("Hardware ID", None::<String>, IDS).provider(data.status("hardware_ids")),
        );
    }
    Ok(Device::new("Идентификаторы оборудования", metrics))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn categories_and_keys_are_bounded() {
        assert_eq!(category(Some("Display")), "gpu");
        assert_eq!(category(None), "other");
        assert_eq!(pnp_key("pci\\Ven_1234").as_deref(), Some("PCI\\VEN_1234"));
        assert_eq!(pnp_key("invalid\n"), None);
    }
}
