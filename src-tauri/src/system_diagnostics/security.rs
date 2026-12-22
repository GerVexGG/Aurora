use super::{
    Area, Section,
    contracts::{Availability as A, Device, Finding, Metric, Severity},
    inventory::{Base, tpm_metric},
    native::{self, Boot, Tpm},
    providers::{self, flag, string, uint},
};
use crate::aurora_core::{contracts::Error, operations::Ticket};
use serde_json::Value;

const BOOT: &str = "Windows · Confirm-SecureBootUEFI";
const BOOT_STATE: &str = "Windows · состояние Secure Boot в реестре";
const GUARD: &str = "CIM · Win32_DeviceGuard";
const FIREWALL: &str = "Windows · Firewall ActiveStore";
const AV: &str = "CIM · SecurityCenter2";
const BITLOCKER: &str = "CIM · Win32_EncryptableVolume";
const READY: &str = "CIM · Win32_Tpm.IsReady";

#[cfg(windows)]
fn boot_state() -> Option<bool> {
    use winreg::{
        RegKey,
        enums::{HKEY_LOCAL_MACHINE, KEY_READ},
    };
    let key = RegKey::predef(HKEY_LOCAL_MACHINE)
        .open_subkey_with_flags(
            r"SYSTEM\CurrentControlSet\Control\SecureBoot\State",
            KEY_READ,
        )
        .ok()?;
    match key.get_value::<u32, _>("UEFISecureBootEnabled").ok()? {
        0 => Some(false),
        1 => Some(true),
        _ => None,
    }
}

#[cfg(not(windows))]
fn boot_state() -> Option<bool> {
    None
}

pub fn secure(boot: Boot, direct: Option<bool>, status: A) -> Metric {
    let (value, availability) = native::secure_boot(boot, direct, status);
    if value.is_some() {
        return Metric::flag("Secure Boot включён", value, BOOT);
    }
    if boot == Boot::Uefi
        && let Some(state) = boot_state()
    {
        return Metric::flag("Secure Boot включён", Some(state), BOOT_STATE);
    }
    let reason = if boot == Boot::Legacy {
        "Windows загружена в Legacy. Состояние UEFI Secure Boot неприменимо к текущей загрузке."
    } else if availability == A::AccessDenied {
        "Штатный запрос требует доступа к настройкам firmware. Состояние загрузки Windows недоступно."
    } else {
        "Windows не сообщила состояние Secure Boot."
    };
    Metric::unavailable("Secure Boot включён", BOOT, availability, reason)
}

fn member(row: &Value, key: &str, code: u64) -> Option<bool> {
    Some(
        row.get(key)?
            .as_array()?
            .iter()
            .any(|v| v.as_u64() == Some(code)),
    )
}

fn vbs(value: Option<u64>) -> Option<&'static str> {
    match value? {
        0 => Some("Выключена"),
        1 => Some("Настроена, не запущена"),
        2 => Some("Работает"),
        _ => None,
    }
}

fn enforcement(value: Option<u64>) -> Option<&'static str> {
    match value? {
        0 => Some("Выключен"),
        1 => Some("Аудит"),
        2 => Some("Принудительное применение"),
        _ => None,
    }
}

pub(super) fn guard_only(ticket: &Ticket) -> Result<providers::Readings, Error> {
    let script = providers::SECURITY_SCRIPT
        .split("Send-Probe 'device_guard'")
        .nth(1)
        .and_then(|tail| tail.split("Send-Probe 'firewall'").next())
        .unwrap_or_default();
    providers::powershell(
        &format!("Send-Probe 'device_guard'{script}"),
        ticket,
        4,
        None,
    )
}

pub fn collect(base: &Base, ticket: &Ticket) -> Result<Section, Error> {
    let wmi = providers::powershell(providers::SECURITY_SCRIPT, ticket, 15, None)?;
    let guard = wmi.first("device_guard");
    let secure = secure(
        base.boot,
        flag(wmi.first("secure_boot"), "Enabled"),
        wmi.status("secure_boot"),
    );
    let hvci = member(guard, "SecurityServicesRunning", 2);
    let mut devices = vec![Device::new(
        "Защита платформы",
        vec![
            secure.clone(),
            Metric::flag(
                "Windows сообщает о поддержке Secure Boot",
                member(guard, "AvailableSecurityProperties", 2),
                GUARD,
            )
            .provider(wmi.status("device_guard")),
            tpm_metric(base.tpm),
            match base.tpm {
                Tpm::Version("2.0") => Metric::flag(
                    "TPM 2.0 готов",
                    flag(wmi.first("tpm_ready"), "Ready"),
                    READY,
                )
                .provider(wmi.status("tpm_ready")),
                Tpm::Unknown(_) => Metric::unavailable(
                    "TPM 2.0 готов",
                    READY,
                    A::Unknown,
                    "Версия TPM не подтверждена службой TBS.",
                ),
                _ => Metric::unavailable(
                    "TPM 2.0 готов",
                    READY,
                    A::Unsupported,
                    "TBS не обнаружила TPM версии 2.0.",
                ),
            },
            Metric::flag("HVCI работает", hvci, GUARD).provider(wmi.status("device_guard")),
            Metric::flag(
                "HVCI настроена",
                member(guard, "SecurityServicesConfigured", 2),
                GUARD,
            )
            .provider(wmi.status("device_guard")),
            Metric::text(
                "VBS",
                vbs(uint(guard, "VirtualizationBasedSecurityStatus")),
                GUARD,
            )
            .provider(wmi.status("device_guard")),
            Metric::text(
                "Code Integrity",
                enforcement(uint(guard, "CodeIntegrityPolicyEnforcementStatus")),
                GUARD,
            )
            .provider(wmi.status("device_guard")),
            Metric::text(
                "User-mode Code Integrity",
                enforcement(uint(guard, "UsermodeCodeIntegrityPolicyEnforcementStatus")),
                GUARD,
            )
            .provider(wmi.status("device_guard")),
        ],
    )];
    let groups = [
        (
            "firewall",
            "Брандмауэр Windows · действующие профили",
            FIREWALL,
        ),
        ("antivirus", "Зарегистрированные антивирусы", AV),
        ("bitlocker", "Защита томов BitLocker", BITLOCKER),
    ];
    for (key, title, source) in groups {
        let mut metrics: Vec<_> = wmi
            .rows(key)
            .iter()
            .map(|row| match key {
                "firewall" => Metric::flag(
                    &string(row, "Name").unwrap_or_else(|| "Профиль".into()),
                    match string(row, "EnabledState").as_deref() {
                        Some("True") => Some(true),
                        Some("False") => Some(false),
                        _ => None,
                    },
                    source,
                ),
                "bitlocker" => Metric::text(
                    &string(row, "DriveLetter").unwrap_or_else(|| "Том".into()),
                    match uint(row, "ProtectionStatus") {
                        Some(0) => Some("Защита выключена"),
                        Some(1) => Some("Защита включена"),
                        _ => None,
                    },
                    source,
                ),
                _ => Metric::text("Регистрация", string(row, "displayName"), source),
            })
            .collect();
        if metrics.is_empty() {
            metrics
                .push(Metric::text("Сведения", None::<String>, source).provider(wmi.status(key)));
        }
        devices.push(Device::new(title, metrics));
    }
    let mut section = Section::new(Area::Security, devices, false);
    section.timings = [
        ("secure_boot", BOOT),
        ("device_guard", GUARD),
        ("firewall", FIREWALL),
        ("antivirus", AV),
        ("bitlocker", BITLOCKER),
        ("tpm_ready", READY),
    ]
    .into_iter()
    .map(|(key, source)| wmi.timing(key, source))
    .collect();
    section.partial = section.timings.iter().any(|t| t.status != A::Available);
    if let Some(active) = hvci {
        section.findings.push(Finding {
            title: "Целостность памяти HVCI".into(),
            category: "Защита Windows",
            status: if active {
                Severity::Healthy
            } else {
                Severity::Information
            },
            source: GUARD,
            evidence: if active {
                "Запущена".into()
            } else {
                "Код HVCI отсутствует среди запущенных служб VBS".into()
            },
            explanation: "Windows сообщила состояние HVCI в текущем сеансе.",
            confidence: "Высокая",
            limitations: "Относится к HVCI, состояние остальных средств защиты независимо.",
            recommendation: "Подробности доступны в разделе безопасности устройства Windows.",
        });
    }
    Ok(section)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reports_actual_and_configured_states_separately() {
        let row =
            serde_json::json!({"SecurityServicesRunning":[1],"SecurityServicesConfigured":[1,2]});
        assert_eq!(member(&row, "SecurityServicesRunning", 2), Some(false));
        assert_eq!(member(&row, "SecurityServicesConfigured", 2), Some(true));
        assert_eq!(member(&Value::Null, "SecurityServicesRunning", 2), None);
        assert_eq!(vbs(Some(2)), Some("Работает"));
        assert_eq!(vbs(Some(1)), Some("Настроена, не запущена"));
        assert_eq!(enforcement(Some(1)), Some("Аудит"));
    }
}
