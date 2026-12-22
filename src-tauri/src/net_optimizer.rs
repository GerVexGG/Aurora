use serde::{Deserialize, Serialize};
use std::collections::HashMap;
#[cfg(test)]
use std::fs;
#[cfg(test)]
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

#[cfg(target_os = "windows")]
use std::os::windows::process::CommandExt;

#[cfg(target_os = "windows")]
use winreg::RegKey;
#[cfg(target_os = "windows")]
use winreg::enums::{HKEY_LOCAL_MACHINE, KEY_READ, KEY_SET_VALUE, KEY_WOW64_64KEY};

#[cfg(target_os = "windows")]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

pub const MEDIA_PROFILE_KEY_PATH: &str =
    r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\Multimedia\SystemProfile";

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(tag = "state", content = "value", rename_all = "snake_case")]
pub enum SavedRegDword {
    Present(u32),
    Absent,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct PacketPriorityBackup {
    pub captured_at: String,
    pub network_throttling_index: Option<SavedRegDword>,
    pub system_responsiveness: Option<SavedRegDword>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct AdapterPropertyBackup {
    pub registry_keyword: String,
    pub display_name: String,
    pub original_registry_value: Option<Vec<String>>,
    pub original_display_value: Option<String>,
    pub applied_registry_value: Option<Vec<String>>,
    pub applied_display_value: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct AdapterTuningBackup {
    pub interface_guid: String,
    pub interface_description: String,
    pub pnp_device_id: String,
    pub mac_address: String,
    pub last_known_name: String,
    pub captured_at: String,
    pub properties: HashMap<String, AdapterPropertyBackup>,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct NetworkOptimizerBackupStore {
    pub version: u32,
    pub packet_priority: Option<PacketPriorityBackup>,
    pub adapters: HashMap<String, AdapterTuningBackup>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct NetworkOptimizerStatus {
    pub can_modify: bool,
    pub packet_priority_enabled: bool,
    pub packet_priority_has_backup: bool,
    pub ethernet_tuned: bool,
    pub ethernet_has_backup: bool,
    pub backed_up_adapters_count: usize,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct LiveAdapterProperty {
    pub registry_keyword: String,
    #[serde(default)]
    pub display_name: String,
    #[serde(default)]
    pub display_value: Option<String>,
    #[serde(default)]
    pub registry_value: Option<Vec<String>>,
    #[serde(default)]
    pub valid_display_values: Vec<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct LiveEthernetAdapter {
    pub interface_guid: String,
    pub name: String,
    #[serde(default)]
    pub interface_description: String,
    #[serde(default)]
    pub pnp_device_id: String,
    #[serde(default)]
    pub mac_address: String,
    #[serde(default)]
    pub properties: Vec<LiveAdapterProperty>,
}

pub fn normalize_adapter_id(raw: &str) -> String {
    raw.trim().to_ascii_uppercase()
}

pub fn adapter_matches_hardware(backup: &AdapterTuningBackup, live: &LiveEthernetAdapter) -> bool {
    normalize_adapter_id(&backup.interface_guid) == normalize_adapter_id(&live.interface_guid)
        && !backup.pnp_device_id.trim().is_empty()
        && backup
            .pnp_device_id
            .eq_ignore_ascii_case(&live.pnp_device_id)
        && !backup.mac_address.trim().is_empty()
        && backup.mac_address.eq_ignore_ascii_case(&live.mac_address)
}

fn valid_guid(guid: &str) -> bool {
    let guid = guid
        .strip_prefix('{')
        .and_then(|inner| inner.strip_suffix('}'))
        .unwrap_or(guid);
    let lengths: Vec<_> = guid.split('-').map(str::len).collect();
    lengths == [8, 4, 4, 4, 12] && guid.bytes().all(|b| b == b'-' || b.is_ascii_hexdigit())
}

fn is_target_keyword(keyword: &str) -> bool {
    matches!(
        keyword
            .trim_start_matches('*')
            .to_ascii_lowercase()
            .as_str(),
        "eee" | "enableeee" | "advancedeee" | "greenethernet" | "interruptmoderation"
    )
}

const JOURNAL_VERSION: u32 = 2;
const MAX_JOURNAL_BYTES: usize = 128 * 1024;
const MAX_PROPERTIES: usize = 8;

fn validate_store(store: &NetworkOptimizerBackupStore) -> Result<(), String> {
    let valid_text = |s: &str, limit: usize| {
        !s.is_empty() && s.len() <= limit && !s.chars().any(char::is_control)
    };
    let valid_values = |values: &Option<Vec<String>>| {
        values.as_ref().is_none_or(|v| {
            !v.is_empty() && v.len() <= 16 && v.iter().all(|s| s.parse::<u32>().is_ok())
        })
    };
    let valid_dword = |value: &Option<SavedRegDword>, max, sentinel| match value {
        Some(SavedRegDword::Present(value)) => *value <= max || Some(*value) == sentinel,
        _ => true,
    };
    if store.version != JOURNAL_VERSION
        || store
            .adapters
            .values()
            .map(|a| a.properties.len())
            .sum::<usize>()
            > MAX_PROPERTIES
        || store.packet_priority.as_ref().is_some_and(|p| {
            !valid_text(&p.captured_at, 64)
                || !valid_dword(&p.network_throttling_index, 70, Some(u32::MAX))
                || !valid_dword(&p.system_responsiveness, 100, None)
        })
    {
        return Err(
            "Системный журнал Network Optimizer имеет неподтверждённую схему или значения".into(),
        );
    }
    for (guid, adapter) in &store.adapters {
        if guid != &normalize_adapter_id(&adapter.interface_guid)
            || !valid_guid(guid)
            || !valid_text(&adapter.pnp_device_id, 512)
            || !valid_text(&adapter.mac_address, 32)
            || !valid_text(&adapter.last_known_name, 256)
            || !valid_text(&adapter.captured_at, 64)
            || adapter.properties.is_empty()
        {
            return Err("Не подтверждена идентичность Ethernet-адаптера в журнале".into());
        }
        for (keyword, prop) in &adapter.properties {
            if keyword != &prop.registry_keyword
                || !is_target_keyword(keyword)
                || !valid_values(&prop.original_registry_value)
                || !valid_values(&prop.applied_registry_value)
                || prop
                    .original_display_value
                    .as_deref()
                    .is_some_and(|s| !valid_text(s, 128))
                || prop
                    .applied_display_value
                    .as_deref()
                    .is_none_or(|s| !valid_text(s, 128))
                || (prop.original_registry_value.is_none() && prop.original_display_value.is_none())
            {
                return Err("Недопустимый параметр Ethernet в системном журнале".into());
            }
        }
    }
    Ok(())
}

fn parse_store(raw: &[u8]) -> Result<NetworkOptimizerBackupStore, String> {
    if raw.len() > MAX_JOURNAL_BYTES {
        return Err("Системный журнал сети превышает допустимый размер".into());
    }
    let store = serde_json::from_slice(raw)
        .map_err(|e| format!("Повреждённый журнал сети оставлен без перезаписи: {e}"))?;
    validate_store(&store)?;
    Ok(store)
}

fn adapter_property_matches(
    current: &LiveAdapterProperty,
    registry: &Option<Vec<String>>,
    display: &Option<String>,
) -> bool {
    registry
        .as_ref()
        .is_none_or(|value| current.registry_value.as_ref() == Some(value))
        && display
            .as_ref()
            .is_none_or(|value| current.display_value.as_ref() == Some(value))
}

fn is_property_already_tuned(prop: &LiveAdapterProperty) -> bool {
    if let Some(ref disp) = prop.display_value {
        let lower = disp.trim().to_ascii_lowercase();
        if matches!(
            lower.as_str(),
            "disabled" | "отключено" | "low" | "низкий" | "низкая"
        ) || lower.contains("disabled")
            || lower.contains("отключ")
        {
            return true;
        }
    }
    false
}

fn pick_tune_display_value(prop: &LiveAdapterProperty) -> Option<String> {
    for v in &prop.valid_display_values {
        let t = v.trim();
        let lower = t.to_ascii_lowercase();
        if lower == "disabled" || lower == "отключено" {
            return Some(t.to_string());
        }
    }
    if prop
        .registry_keyword
        .to_ascii_lowercase()
        .contains("interrupt")
    {
        for v in &prop.valid_display_values {
            let t = v.trim();
            let lower = t.to_ascii_lowercase();
            if lower.contains("low") || lower.contains("низк") {
                return Some(t.to_string());
            }
        }
    }
    None
}

pub trait NetworkOptimizerBackend: Send + Sync {
    fn is_elevated_admin(&self) -> bool;
    fn now_timestamp(&self) -> String;
    fn read_mm_dword(&self, value_name: &str) -> Result<SavedRegDword, String>;
    fn write_mm_dword(&self, value_name: &str, value: &SavedRegDword) -> Result<(), String>;
    fn list_active_ethernet_adapters(&self) -> Result<Vec<LiveEthernetAdapter>, String>;
    fn set_adapter_property(
        &self,
        adapter: &AdapterTuningBackup,
        property: &AdapterPropertyBackup,
        restoring: bool,
    ) -> Result<Option<Vec<String>>, String>;
}

pub struct WindowsNetworkOptimizerBackend;

fn network_process_output(out: crate::bounded_process::Output) -> Result<String, String> {
    if out.timed_out {
        return Err("Истекло время ожидания сетевой операции PowerShell".into());
    }
    if out.stdout_truncated || out.stderr_truncated {
        return Err("PowerShell вернул неполный результат сетевой операции".into());
    }
    if out.exit_code == Some(0) {
        return Ok(String::from_utf8_lossy(&out.stdout).into_owned());
    }
    let error = String::from_utf8_lossy(&out.stderr);
    if error.trim().is_empty() {
        return Err(format!("PowerShell завершился с кодом {:?}", out.exit_code));
    }
    Err(error.trim().to_owned())
}

impl WindowsNetworkOptimizerBackend {
    fn run_powershell(script: &str, envs: &[(&str, &str)]) -> Result<String, String> {
        let mut cmd = crate::windows_host::system_command("powershell.exe");
        cmd.args([
            "-NoLogo",
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            script,
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
        for (k, v) in envs {
            cmd.env(k, v);
        }
        #[cfg(target_os = "windows")]
        cmd.creation_flags(CREATE_NO_WINDOW);

        let out =
            crate::bounded_process::run(cmd, std::time::Duration::from_secs(20), 1024 * 1024)?;
        network_process_output(out)
    }

    #[cfg(target_os = "windows")]
    fn open_mm_key(writable: bool) -> Result<RegKey, String> {
        let flags = if writable {
            KEY_READ | KEY_SET_VALUE | KEY_WOW64_64KEY
        } else {
            KEY_READ | KEY_WOW64_64KEY
        };
        RegKey::predef(HKEY_LOCAL_MACHINE)
            .open_subkey_with_flags(MEDIA_PROFILE_KEY_PATH, flags)
            .map_err(|e| format!("Не удалось открыть ветку SystemProfile: {e}"))
    }
}

impl NetworkOptimizerBackend for WindowsNetworkOptimizerBackend {
    fn is_elevated_admin(&self) -> bool {
        crate::check_is_elevated_admin()
    }

    fn now_timestamp(&self) -> String {
        let secs = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        secs.to_string()
    }

    fn read_mm_dword(&self, value_name: &str) -> Result<SavedRegDword, String> {
        #[cfg(target_os = "windows")]
        {
            let key = Self::open_mm_key(false)?;
            match key.get_value::<u32, _>(value_name) {
                Ok(v) => Ok(SavedRegDword::Present(v)),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(SavedRegDword::Absent),
                Err(e) => Err(format!("Ошибка чтения параметра реестра {value_name}: {e}")),
            }
        }
        #[cfg(not(target_os = "windows"))]
        {
            let _ = value_name;
            Ok(SavedRegDword::Absent)
        }
    }

    fn write_mm_dword(&self, value_name: &str, value: &SavedRegDword) -> Result<(), String> {
        #[cfg(target_os = "windows")]
        {
            let key = Self::open_mm_key(true)?;
            match value {
                SavedRegDword::Present(v) => key
                    .set_value(value_name, v)
                    .map_err(|e| format!("Не удалось записать {value_name}={v}: {e}")),
                SavedRegDword::Absent => match key.delete_value(value_name) {
                    Ok(()) => Ok(()),
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
                    Err(e) => Err(format!(
                        "Не удалось удалить параметр {value_name} при восстановлении: {e}"
                    )),
                },
            }
        }
        #[cfg(not(target_os = "windows"))]
        {
            let _ = (value_name, value);
            Err("Настройка доступна только в Windows".to_string())
        }
    }

    fn list_active_ethernet_adapters(&self) -> Result<Vec<LiveEthernetAdapter>, String> {
        let script = r#"
$adapters = @()
Get-NetAdapter -Physical -ErrorAction SilentlyContinue | Where-Object { $_.Status -eq 'Up' } | ForEach-Object {
  $guid = ([string]$_.InterfaceGuid).Trim()
  if (-not $guid) { return }
  $props = @()
  Get-NetAdapterAdvancedProperty -Name ([WildcardPattern]::Escape($_.Name)) -ErrorAction SilentlyContinue | ForEach-Object {
    $kw = [string]$_.RegistryKeyword
    if ($kw -match 'EEE|GreenEthernet|InterruptModeration') {
      $regVals = $null
      if ($null -ne $_.RegistryValue) {
        $regVals = @()
        foreach ($rv in @($_.RegistryValue)) { $regVals += [string]$rv }
      }
      $validVals = @()
      if ($null -ne $_.ValidDisplayValues) {
        foreach ($vv in @($_.ValidDisplayValues)) { $validVals += [string]$vv }
      }
      $dispVal = $null
      if ($null -ne $_.DisplayValue) { $dispVal = [string]$_.DisplayValue }
      $props += [PSCustomObject]@{
        registry_keyword = $kw
        display_name = [string]$_.DisplayName
        display_value = $dispVal
        registry_value = $regVals
        valid_display_values = @($validVals)
      }
    }
  }
  $adapters += [PSCustomObject]@{
    interface_guid = $guid
    name = [string]$_.Name
    interface_description = [string]$_.InterfaceDescription
    pnp_device_id = [string]$_.PnPDeviceID
    mac_address = [string]$_.MacAddress
    properties = @($props)
  }
}
ConvertTo-Json -InputObject @($adapters) -Depth 6 -Compress
"#;
        let out = Self::run_powershell(script, &[])?;
        let trimmed = out.trim();
        if trimmed.is_empty() || trimmed == "null" {
            return Ok(Vec::new());
        }
        let val: serde_json::Value = serde_json::from_str(trimmed)
            .map_err(|e| format!("Не удалось разобрать параметры сетевых адаптеров: {e}"))?;
        match val {
            serde_json::Value::Array(arr) => serde_json::from_value(serde_json::Value::Array(arr))
                .map_err(|e| format!("Ошибка структуры сетевых адаптеров: {e}")),
            obj @ serde_json::Value::Object(_) => {
                let one: LiveEthernetAdapter = serde_json::from_value(obj)
                    .map_err(|e| format!("Ошибка разбора адаптера: {e}"))?;
                Ok(vec![one])
            }
            _ => Ok(Vec::new()),
        }
    }

    fn set_adapter_property(
        &self,
        adapter: &AdapterTuningBackup,
        property: &AdapterPropertyBackup,
        restoring: bool,
    ) -> Result<Option<Vec<String>>, String> {
        let (expected_registry, expected_display, registry_value, display_value) = if restoring {
            (
                &property.applied_registry_value,
                &property.applied_display_value,
                &property.original_registry_value,
                &property.original_display_value,
            )
        } else {
            (
                &property.original_registry_value,
                &property.original_display_value,
                &property.applied_registry_value,
                &property.applied_display_value,
            )
        };
        let reg_json = match registry_value {
            Some(vals) => serde_json::to_string(vals)
                .map_err(|e| format!("Ошибка сериализации RegistryValue: {e}"))?,
            None => String::new(),
        };
        let disp = display_value.as_deref().unwrap_or("");
        let expected_json = expected_registry
            .as_ref()
            .map(serde_json::to_string)
            .transpose()
            .map_err(|e| e.to_string())?
            .unwrap_or_default();
        let script = r#"
$ErrorActionPreference = 'Stop'
$guid = $env:NEXUS_OPT_GUID
$kw = $env:NEXUS_OPT_KEYWORD
$disp = $env:NEXUS_OPT_DISP
$regJson = $env:NEXUS_OPT_REG_JSON
$expected = $env:NEXUS_OPT_EXPECTED
$expectedDisplay = $env:NEXUS_OPT_EXPECTED_DISPLAY

$adapter = Get-NetAdapter -Physical -ErrorAction SilentlyContinue | Where-Object {
  ([string]$_.InterfaceGuid).Trim().Equals($guid, 'OrdinalIgnoreCase')
} | Select-Object -First 1

if (-not $adapter -or
    -not ([string]$adapter.PnPDeviceID).Equals($env:NEXUS_OPT_PNP, 'OrdinalIgnoreCase') -or
    -not ([string]$adapter.MacAddress).Equals($env:NEXUS_OPT_MAC, 'OrdinalIgnoreCase')) {
  throw "Не подтверждена идентичность сетевого адаптера"
}

$adapterName = [WildcardPattern]::Escape($adapter.Name)
$current = Get-NetAdapterAdvancedProperty -Name $adapterName -RegistryKeyword $kw -ErrorAction Stop
if (@($current).Count -ne 1 -or
    ($expectedDisplay -and ([string]$current.DisplayValue -cne $expectedDisplay)) -or
    ($expected -and ((@($current.RegistryValue) -join ',') -cne (@(ConvertFrom-Json $expected) -join ',')))) {
  throw "Параметр Ethernet изменился, запись прервана"
}
if ($regJson) {
  $vals = @(ConvertFrom-Json $regJson)
  Set-NetAdapterAdvancedProperty -Name $adapterName -RegistryKeyword $kw -RegistryValue $vals -NoRestart -ErrorAction Stop
} elseif ($disp) {
  Set-NetAdapterAdvancedProperty -Name $adapterName -RegistryKeyword $kw -DisplayValue $disp -NoRestart -ErrorAction Stop
} else {
  throw "Отсутствует подтверждённое значение параметра Ethernet"
}

$current = Get-NetAdapterAdvancedProperty -Name $adapterName -RegistryKeyword $kw -ErrorAction Stop
if (@($current).Count -ne 1) { throw "Не удалось перепроверить параметр Ethernet" }
if ($regJson -and ((@($current.RegistryValue) -join ',') -cne ($vals -join ','))) {
  throw "Драйвер не подтвердил сохранение указанного параметра"
}
if (-not $regJson -and ([string]$current.DisplayValue -cne $disp)) {
  throw "Драйвер не подтвердил сохранение указанного параметра"
}
if ($null -eq $current.RegistryValue -or @($current.RegistryValue).Count -eq 0) {
  'null'
} else {
  ConvertTo-Json -InputObject @($current.RegistryValue | ForEach-Object { [string]$_ }) -Compress
}

"#;
        let confirmed = Self::run_powershell(
            script,
            &[
                ("NEXUS_OPT_GUID", &adapter.interface_guid),
                ("NEXUS_OPT_KEYWORD", &property.registry_keyword),
                ("NEXUS_OPT_PNP", &adapter.pnp_device_id),
                ("NEXUS_OPT_MAC", &adapter.mac_address),
                ("NEXUS_OPT_EXPECTED", &expected_json),
                (
                    "NEXUS_OPT_EXPECTED_DISPLAY",
                    expected_display.as_deref().unwrap_or(""),
                ),
                ("NEXUS_OPT_DISP", disp),
                ("NEXUS_OPT_REG_JSON", &reg_json),
            ],
        )?;
        serde_json::from_str(confirmed.trim())
            .map_err(|e| format!("Не удалось подтвердить текущее значение параметра Ethernet: {e}"))
    }
}

pub struct NetworkOptimizerManager {
    #[cfg(test)]
    fixture_path: Option<PathBuf>,
    backend: Arc<dyn NetworkOptimizerBackend>,
    op_lock: Mutex<()>,
}

impl NetworkOptimizerManager {
    pub fn new() -> Self {
        Self {
            #[cfg(test)]
            fixture_path: None,
            backend: Arc::new(WindowsNetworkOptimizerBackend),
            op_lock: Mutex::new(()),
        }
    }

    #[cfg(test)]
    pub fn with_path_and_backend(path: PathBuf, backend: Arc<dyn NetworkOptimizerBackend>) -> Self {
        Self {
            fixture_path: Some(path),
            backend,
            op_lock: Mutex::new(()),
        }
    }

    fn load_store(&self) -> Result<NetworkOptimizerBackupStore, String> {
        #[cfg(test)]
        if let Some(path) = &self.fixture_path {
            use std::io::Read;
            let raw = match fs::File::open(path) {
                Ok(file) => {
                    let mut raw = Vec::new();
                    file.take(MAX_JOURNAL_BYTES as u64 + 1)
                        .read_to_end(&mut raw)
                        .map_err(|e| e.to_string())?;
                    Some(raw)
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
                Err(error) => return Err(error.to_string()),
            };
            return Self::decode(raw);
        }
        #[cfg(windows)]
        return Self::decode(crate::network_journal::read()?);
        #[cfg(not(windows))]
        Err("Системный журнал Network Optimizer доступен только в Windows".into())
    }

    fn decode(bytes: Option<Vec<u8>>) -> Result<NetworkOptimizerBackupStore, String> {
        bytes.as_deref().map(parse_store).unwrap_or_else(|| {
            Ok(NetworkOptimizerBackupStore {
                version: JOURNAL_VERSION,
                ..Default::default()
            })
        })
    }

    fn save_store(&self, store: &NetworkOptimizerBackupStore) -> Result<(), String> {
        validate_store(store)?;
        let bytes = serde_json::to_vec(store).map_err(|e| e.to_string())?;
        if bytes.len() > MAX_JOURNAL_BYTES {
            return Err("Системный журнал сети превышает лимит записи".into());
        }
        #[cfg(test)]
        if let Some(path) = &self.fixture_path {
            if store.packet_priority.is_none() && store.adapters.is_empty() {
                return match fs::remove_file(path) {
                    Ok(()) => Ok(()),
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
                    Err(error) => Err(error.to_string()),
                };
            }
            return crate::aurora_core::atomic_file(path, &bytes, true).map_err(|e| e.to_string());
        }
        #[cfg(windows)]
        return crate::network_journal::write(bytes);
        #[cfg(not(windows))]
        Err("Системный журнал Network Optimizer доступен только в Windows".into())
    }

    #[cfg(windows)]
    fn registry_guard(&self) -> Result<Option<crate::network_journal::RegistryGuard>, String> {
        #[cfg(test)]
        if self.fixture_path.is_some() {
            return Ok(None);
        }
        crate::network_journal::RegistryGuard::acquire().map(Some)
    }

    fn write_dword_verified(&self, name: &str, value: &SavedRegDword) -> Result<(), String> {
        self.backend.write_mm_dword(name, value)?;
        if self.backend.read_mm_dword(name)? != *value {
            return Err(format!("Windows не подтвердила запись {name}"));
        }
        Ok(())
    }

    pub fn get_packet_priority(&self) -> Result<bool, String> {
        let throttle = self.backend.read_mm_dword("NetworkThrottlingIndex")?;
        let resp = self.backend.read_mm_dword("SystemResponsiveness")?;
        Ok(throttle == SavedRegDword::Present(u32::MAX) && resp == SavedRegDword::Present(0))
    }

    pub fn set_packet_priority(&self, enabled: bool) -> Result<String, String> {
        if !self.backend.is_elevated_admin() {
            return Err("Требуются подтверждённые права администратора Windows".to_string());
        }

        let _lock = self
            .op_lock
            .lock()
            .map_err(|_| "Менеджер сетевых настроек заблокирован".to_string())?;

        #[cfg(windows)]
        let _registry = self.registry_guard()?;
        let mut store = self.load_store()?;

        if enabled {
            let orig_nti = self.backend.read_mm_dword("NetworkThrottlingIndex")?;
            let orig_sr = self.backend.read_mm_dword("SystemResponsiveness")?;

            if orig_nti == SavedRegDword::Present(u32::MAX)
                && orig_sr == SavedRegDword::Present(0)
                && store.packet_priority.is_none()
            {
                return Err("Приоритет уже настроен, а его исходные значения не подтверждены системным журналом.".into());
            }
            let had_existing_backup = store.packet_priority.is_some();
            if had_existing_backup {
                return Err("Уже есть незакрытое изменение приоритета. Сначала проверьте и восстановите исходное состояние.".into());
            }
            if store.packet_priority.is_none() {
                store.packet_priority = Some(PacketPriorityBackup {
                    captured_at: self.backend.now_timestamp(),
                    network_throttling_index: Some(orig_nti.clone()),
                    system_responsiveness: Some(orig_sr.clone()),
                });
                self.save_store(&store)?;
            }

            if let Err(err1) = self
                .write_dword_verified("NetworkThrottlingIndex", &SavedRegDword::Present(u32::MAX))
            {
                if self
                    .backend
                    .read_mm_dword("NetworkThrottlingIndex")
                    .ok()
                    .as_ref()
                    == Some(&orig_nti)
                {
                    store.packet_priority = None;
                    self.save_store(&store).map_err(|e| {
                        format!("Операция не завершена, журнал не подтверждён: {e}")
                    })?;
                }
                return Err(format!("Ошибка включения приоритета пакетов: {err1}"));
            }

            if let Err(err2) =
                self.write_dword_verified("SystemResponsiveness", &SavedRegDword::Present(0))
            {
                // Транзакционный откат первого параметра при сбое второго
                let saved_nti = store
                    .packet_priority
                    .as_ref()
                    .and_then(|b| b.network_throttling_index.clone())
                    .unwrap_or(orig_nti.clone());
                match self.write_dword_verified("NetworkThrottlingIndex", &saved_nti) {
                    Ok(()) => {
                        if self
                            .backend
                            .read_mm_dword("SystemResponsiveness")
                            .ok()
                            .as_ref()
                            == Some(&orig_sr)
                        {
                            store.packet_priority = None;
                            self.save_store(&store).map_err(|e| {
                                format!("Операция не завершена, журнал не подтверждён: {e}")
                            })?;
                        }
                        return Err(format!(
                            "Частичный сбой настройки SystemResponsiveness ({err2}). Параметр NetworkThrottlingIndex успешно откачен к исходному состоянию."
                        ));
                    }
                    Err(rb_err) => {
                        self.save_store(&store).map_err(|e| {
                            format!("Операция не завершена, журнал не подтверждён: {e}")
                        })?;
                        return Err(format!(
                            "Частичный сбой: NetworkThrottlingIndex изменён, SystemResponsiveness не применён ({err2}), откат не удался ({rb_err}). Резервная копия сохранена."
                        ));
                    }
                }
            }

            Ok(
                "Игровой приоритет сетевых пакетов включён (исходные значения сохранены)"
                    .to_string(),
            )
        } else {
            let Some(mut backup) = store.packet_priority.take() else {
                return Err(
                    "Нет доверенной резервной копии. Записи предыдущих версий из профиля не используются для изменения сети."
                        .to_string(),
                );
            };

            for (name, original, applied) in [
                (
                    "NetworkThrottlingIndex",
                    backup.network_throttling_index.clone(),
                    u32::MAX,
                ),
                (
                    "SystemResponsiveness",
                    backup.system_responsiveness.clone(),
                    0,
                ),
            ] {
                if let Some(original) = original {
                    let live = self.backend.read_mm_dword(name)?;
                    if live == original {
                        if name == "NetworkThrottlingIndex" {
                            backup.network_throttling_index = None;
                        } else {
                            backup.system_responsiveness = None;
                        }
                    } else if live != SavedRegDword::Present(applied) {
                        return Err(format!(
                            "Конфликт восстановления: состояние {name} изменилось после оптимизации"
                        ));
                    }
                }
            }
            let mut restored: Vec<&str> = Vec::new();
            let mut failed: Vec<String> = Vec::new();

            if let Some(ref orig_nti) = backup.network_throttling_index {
                match self.write_dword_verified("NetworkThrottlingIndex", orig_nti) {
                    Ok(()) => {
                        backup.network_throttling_index = None;
                        restored.push("NetworkThrottlingIndex");
                    }
                    Err(e) => failed.push(format!("NetworkThrottlingIndex: {e}")),
                }
            }

            if let Some(ref orig_sr) = backup.system_responsiveness {
                match self.write_dword_verified("SystemResponsiveness", orig_sr) {
                    Ok(()) => {
                        backup.system_responsiveness = None;
                        restored.push("SystemResponsiveness");
                    }
                    Err(e) => failed.push(format!("SystemResponsiveness: {e}")),
                }
            }

            if backup.network_throttling_index.is_some() || backup.system_responsiveness.is_some() {
                store.packet_priority = Some(backup);
            }
            self.save_store(&store)?;

            if !failed.is_empty() {
                return Err(format!(
                    "Частичный откат приоритета пакетов. Восстановлены: [{}]. Ошибки: [{}]. Невосстановленные исходные значения сохранены в резервной копии.",
                    if restored.is_empty() {
                        "нет".to_string()
                    } else {
                        restored.join(", ")
                    },
                    failed.join("; ")
                ));
            }

            Ok(format!(
                "Восстановлены исходные системные значения: {}",
                restored.join(", ")
            ))
        }
    }

    pub fn get_ethernet_tuned(&self) -> Result<bool, String> {
        let adapters = self.backend.list_active_ethernet_adapters()?;
        let mut seen = 0usize;
        let mut tuned = 0usize;
        for adapter in adapters {
            for prop in adapter.properties {
                if is_target_keyword(&prop.registry_keyword) {
                    seen += 1;
                    if is_property_already_tuned(&prop) {
                        tuned += 1;
                    }
                }
            }
        }
        Ok(seen > 0 && tuned == seen)
    }

    pub fn get_status(&self) -> Result<NetworkOptimizerStatus, String> {
        let store = self.load_store()?;
        let packet_priority_enabled = self.get_packet_priority().unwrap_or(false);
        let ethernet_tuned = self.get_ethernet_tuned().unwrap_or(false);
        let backed_up_adapters_count = store
            .adapters
            .values()
            .filter(|a| !a.properties.is_empty())
            .count();
        Ok(NetworkOptimizerStatus {
            can_modify: self.backend.is_elevated_admin(),
            packet_priority_enabled,
            packet_priority_has_backup: store.packet_priority.is_some(),
            ethernet_tuned,
            ethernet_has_backup: backed_up_adapters_count > 0,
            backed_up_adapters_count,
        })
    }

    pub fn tune_ethernet_adapter(&self) -> Result<String, String> {
        if !self.backend.is_elevated_admin() {
            return Err("Требуются подтверждённые права администратора Windows".to_string());
        }

        let _lock = self
            .op_lock
            .lock()
            .map_err(|_| "Менеджер сетевых настроек заблокирован".to_string())?;

        #[cfg(windows)]
        let _registry = self.registry_guard()?;
        let mut store = self.load_store()?;
        let live_adapters = self.backend.list_active_ethernet_adapters()?;

        struct PlannedChange {
            guid: String,
            adapter_name: String,
            keyword: String,
            backup: AdapterPropertyBackup,
        }

        let mut plan: Vec<PlannedChange> = Vec::new();
        let now_ts = self.backend.now_timestamp();

        for adapter in &live_adapters {
            let guid = normalize_adapter_id(&adapter.interface_guid);
            if !valid_guid(&guid)
                || adapter.pnp_device_id.is_empty()
                || adapter.mac_address.is_empty()
            {
                continue;
            }
            for prop in &adapter.properties {
                if !is_target_keyword(&prop.registry_keyword) {
                    continue;
                }
                if is_property_already_tuned(prop) {
                    continue;
                }
                let Some(choice) = pick_tune_display_value(prop) else {
                    continue;
                };

                let entry =
                    store
                        .adapters
                        .entry(guid.clone())
                        .or_insert_with(|| AdapterTuningBackup {
                            interface_guid: guid.clone(),
                            interface_description: adapter.interface_description.clone(),
                            pnp_device_id: adapter.pnp_device_id.clone(),
                            mac_address: adapter.mac_address.clone(),
                            last_known_name: adapter.name.clone(),
                            captured_at: now_ts.clone(),
                            properties: HashMap::new(),
                        });

                if !adapter_matches_hardware(entry, adapter)
                    || entry.properties.contains_key(&prop.registry_keyword)
                {
                    return Err("Незакрытый или конфликтующий журнал Ethernet. Сначала проверьте существующие изменения.".into());
                }
                let backup = entry
                    .properties
                    .entry(prop.registry_keyword.clone())
                    .or_insert_with(|| AdapterPropertyBackup {
                        registry_keyword: prop.registry_keyword.clone(),
                        display_name: prop.display_name.clone(),
                        original_registry_value: prop.registry_value.clone(),
                        original_display_value: prop.display_value.clone(),
                        applied_registry_value: None,
                        applied_display_value: Some(choice.clone()),
                    })
                    .clone();

                plan.push(PlannedChange {
                    guid: guid.clone(),
                    adapter_name: adapter.name.clone(),
                    keyword: prop.registry_keyword.clone(),
                    backup,
                });
            }
        }

        if plan.is_empty() {
            // Очистим пустые записи адаптеров если ничего не запланировано и не было старых свойств
            store.adapters.retain(|_, a| !a.properties.is_empty());
            return Err(
                "У активных физических Ethernet-адаптеров не найдены неизменённые параметры EEE, Green Ethernet или Interrupt Moderation"
                    .to_string(),
            );
        }

        // Атомарно сохраняем исходные значения ПЕРЕД модификацией драйвера
        self.save_store(&store)?;

        let mut applied: Vec<PlannedChange> = Vec::new();
        let mut iter = plan.into_iter();
        while let Some(mut item) = iter.next() {
            match self.backend.set_adapter_property(
                store
                    .adapters
                    .get(&item.guid)
                    .ok_or("Нет записи адаптера в системном журнале")?,
                &item.backup,
                false,
            ) {
                Ok(registry) => {
                    item.backup.applied_registry_value = registry;
                    let saved = store
                        .adapters
                        .get_mut(&item.guid)
                        .and_then(|a| a.properties.get_mut(&item.keyword))
                        .ok_or("Нет точки восстановления только что изменённого свойства")?;
                    saved.applied_registry_value = item.backup.applied_registry_value.clone();
                    self.save_store(&store).map_err(|error| format!(
                        "Параметр изменился, но журнал результата не сохранён: {error}. Исходный снимок сохранён; состояние требует проверки."
                    ))?;
                    applied.push(item);
                }
                Err(apply_err) => {
                    // Частичный сбой -> транзакционный откат применённых свойств
                    let mut rolled_back: Vec<String> = Vec::new();
                    let mut rollback_failed: Vec<String> = Vec::new();

                    for prev in applied.iter().rev() {
                        match self.backend.set_adapter_property(
                            store
                                .adapters
                                .get(&prev.guid)
                                .ok_or("Нет записи адаптера для отката")?,
                            &prev.backup,
                            true,
                        ) {
                            Ok(_) => {
                                rolled_back.push(format!("{}/{}", prev.adapter_name, prev.keyword));
                                if let Some(ad) = store.adapters.get_mut(&prev.guid) {
                                    ad.properties.remove(&prev.keyword);
                                }
                            }
                            Err(rb_err) => {
                                rollback_failed.push(format!(
                                    "{}/{} ({rb_err})",
                                    prev.adapter_name, prev.keyword
                                ));
                            }
                        }
                    }

                    // An error can follow a completed write. Keep uncertain fields in the journal.
                    if let Ok(snapshot) = self.backend.list_active_ethernet_adapters() {
                        for unapplied in std::iter::once(item).chain(iter) {
                            let Some(record) = store.adapters.get_mut(&unapplied.guid) else {
                                continue;
                            };
                            let unchanged = snapshot
                                .iter()
                                .find(|live| adapter_matches_hardware(record, live))
                                .and_then(|live| {
                                    live.properties
                                        .iter()
                                        .find(|prop| prop.registry_keyword == unapplied.keyword)
                                })
                                .is_some_and(|prop| {
                                    adapter_property_matches(
                                        prop,
                                        &unapplied.backup.original_registry_value,
                                        &unapplied.backup.original_display_value,
                                    )
                                });
                            if unchanged {
                                record.properties.remove(&unapplied.keyword);
                            }
                        }
                    }
                    store.adapters.retain(|_, a| !a.properties.is_empty());
                    self.save_store(&store).map_err(|e| {
                        format!("Операция не завершена, журнал не подтверждён: {e}")
                    })?;

                    let last_err_detail = rolled_back.join(", ");
                    return Err(format!(
                        "Сбой применения параметра драйвера ({apply_err}). Откачены: [{}]. Ошибки отката: [{}].",
                        if last_err_detail.is_empty() {
                            "нет".to_string()
                        } else {
                            last_err_detail
                        },
                        if rollback_failed.is_empty() {
                            "нет".to_string()
                        } else {
                            rollback_failed.join("; ")
                        }
                    ));
                }
            }
        }

        Ok(format!(
            "Оптимизировано параметров адаптера (с сохранением исходных): {}",
            applied.len()
        ))
    }

    pub fn set_ethernet_tuned(&self, enabled: bool) -> Result<String, String> {
        if enabled {
            return self.tune_ethernet_adapter();
        }
        if !self.backend.is_elevated_admin() {
            return Err("Требуются подтверждённые права администратора Windows".to_string());
        }

        let _lock = self
            .op_lock
            .lock()
            .map_err(|_| "Менеджер сетевых настроек заблокирован".to_string())?;

        #[cfg(windows)]
        let _registry = self.registry_guard()?;
        let mut store = self.load_store()?;
        if store.adapters.is_empty() {
            return Err(
                "Резервная копия параметров Ethernet-адаптера не найдена — AURORA не меняет настройки драйвера, которые он не изменял"
                    .to_string(),
            );
        }

        let live_adapters = self.backend.list_active_ethernet_adapters()?;
        let mut live_by_guid: HashMap<String, &LiveEthernetAdapter> = HashMap::new();
        for adapter in &live_adapters {
            live_by_guid.insert(normalize_adapter_id(&adapter.interface_guid), adapter);
        }

        let mut restored_labels: Vec<String> = Vec::new();
        let mut failed_labels: Vec<String> = Vec::new();
        let mut missing_or_replaced: Vec<String> = Vec::new();

        let guids: Vec<String> = store.adapters.keys().cloned().collect();
        for guid in guids {
            let Some(adapter_backup) = store.adapters.get_mut(&guid) else {
                continue;
            };
            let Some(live) = live_by_guid.get(&guid).copied() else {
                missing_or_replaced.push(format!(
                    "{} ({}) — адаптер удалён или отключён",
                    adapter_backup.last_known_name, guid
                ));
                continue;
            };

            if !adapter_matches_hardware(adapter_backup, live) {
                missing_or_replaced.push(format!(
                    "{} ({}) — оборудование адаптера изменилось (PnP/описание не совпадает)",
                    adapter_backup.last_known_name, guid
                ));
                continue;
            }

            let keywords: Vec<String> = adapter_backup.properties.keys().cloned().collect();
            for kw in keywords {
                let Some(prop_backup) = adapter_backup.properties.get(&kw).cloned() else {
                    continue;
                };
                let current = live
                    .properties
                    .iter()
                    .find(|property| property.registry_keyword == kw);
                let Some(current) = current else {
                    failed_labels.push(format!("{}/{}: параметр отсутствует", live.name, kw));
                    continue;
                };
                if adapter_property_matches(
                    current,
                    &prop_backup.original_registry_value,
                    &prop_backup.original_display_value,
                ) {
                    adapter_backup.properties.remove(&kw);
                    restored_labels.push(format!("{}/{}", live.name, kw));
                    continue;
                }
                if current.registry_value != prop_backup.applied_registry_value
                    || !adapter_property_matches(
                        current,
                        &prop_backup.applied_registry_value,
                        &prop_backup.applied_display_value,
                    )
                {
                    failed_labels.push(format!(
                        "{}/{}: текущее значение отличается от применённого",
                        live.name, kw
                    ));
                    continue;
                }
                match self
                    .backend
                    .set_adapter_property(adapter_backup, &prop_backup, true)
                {
                    Ok(_) => {
                        adapter_backup.properties.remove(&kw);
                        restored_labels.push(format!("{}/{}", live.name, kw));
                    }
                    Err(err) => {
                        failed_labels.push(format!("{}/{}: {err}", live.name, kw));
                    }
                }
            }
        }

        store.adapters.retain(|_, a| !a.properties.is_empty());
        self.save_store(&store)?;

        if !failed_labels.is_empty() || !missing_or_replaced.is_empty() {
            return Err(format!(
                "Неполное восстановление параметров адаптера. Восстановлены: [{}]. Ошибки: [{}]. Недоступные/заменённые адаптеры: [{}]. Остальные резервные копии сохранены.",
                if restored_labels.is_empty() {
                    "нет".to_string()
                } else {
                    restored_labels.join(", ")
                },
                if failed_labels.is_empty() {
                    "нет".to_string()
                } else {
                    failed_labels.join("; ")
                },
                if missing_or_replaced.is_empty() {
                    "нет".to_string()
                } else {
                    missing_or_replaced.join("; ")
                }
            ));
        }

        Ok(format!(
            "Восстановлены исходные параметры адаптера ({}): {}",
            restored_labels.len(),
            restored_labels.join(", ")
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct MockNetBackend {
        is_admin: Mutex<bool>,
        mm_values: Mutex<HashMap<String, SavedRegDword>>,
        fail_mm_write: Mutex<Option<String>>,
        adapters: Mutex<Vec<LiveEthernetAdapter>>,
        fail_prop_set: Mutex<HashMap<(String, String), String>>,
        fail_prop_after_count: Mutex<Option<usize>>,
        prop_set_calls: Mutex<usize>,
    }

    impl MockNetBackend {
        fn new() -> Self {
            Self {
                is_admin: Mutex::new(true),
                mm_values: Mutex::new(HashMap::new()),
                fail_mm_write: Mutex::new(None),
                adapters: Mutex::new(Vec::new()),
                fail_prop_set: Mutex::new(HashMap::new()),
                fail_prop_after_count: Mutex::new(None),
                prop_set_calls: Mutex::new(0),
            }
        }
    }

    impl NetworkOptimizerBackend for MockNetBackend {
        fn is_elevated_admin(&self) -> bool {
            *self.is_admin.lock().unwrap()
        }

        fn now_timestamp(&self) -> String {
            "1795000000".to_string()
        }

        fn read_mm_dword(&self, value_name: &str) -> Result<SavedRegDword, String> {
            Ok(self
                .mm_values
                .lock()
                .unwrap()
                .get(value_name)
                .cloned()
                .unwrap_or(SavedRegDword::Absent))
        }

        fn write_mm_dword(&self, value_name: &str, value: &SavedRegDword) -> Result<(), String> {
            if self.fail_mm_write.lock().unwrap().as_deref() == Some(value_name) {
                return Err(format!("mock write failure for {value_name}"));
            }
            let mut g = self.mm_values.lock().unwrap();
            match value {
                SavedRegDword::Present(v) => {
                    g.insert(value_name.to_string(), SavedRegDword::Present(*v));
                }
                SavedRegDword::Absent => {
                    g.remove(value_name);
                }
            }
            Ok(())
        }

        fn list_active_ethernet_adapters(&self) -> Result<Vec<LiveEthernetAdapter>, String> {
            Ok(self.adapters.lock().unwrap().clone())
        }

        fn set_adapter_property(
            &self,
            adapter_identity: &AdapterTuningBackup,
            property: &AdapterPropertyBackup,
            restoring: bool,
        ) -> Result<Option<Vec<String>>, String> {
            {
                let mut calls = self.prop_set_calls.lock().unwrap();
                *calls += 1;
                if let Some(limit) = *self.fail_prop_after_count.lock().unwrap() {
                    if *calls == limit {
                        return Err(format!("mock injected failure on call #{calls}"));
                    }
                }
            }
            let key = (
                normalize_adapter_id(&adapter_identity.interface_guid),
                property.registry_keyword.clone(),
            );
            if let Some(err) = self.fail_prop_set.lock().unwrap().get(&key) {
                return Err(err.clone());
            }

            let mut adapters = self.adapters.lock().unwrap();
            let adapter = adapters
                .iter_mut()
                .find(|a| normalize_adapter_id(&a.interface_guid) == key.0)
                .ok_or_else(|| "adapter not found".to_string())?;
            if !adapter_matches_hardware(adapter_identity, adapter) {
                return Err("mock device conflict".into());
            }
            let prop = adapter
                .properties
                .iter_mut()
                .find(|p| p.registry_keyword == property.registry_keyword)
                .ok_or_else(|| "property not found".to_string())?;
            let (before_registry, before_display, after_registry, after_display) = if restoring {
                (
                    &property.applied_registry_value,
                    &property.applied_display_value,
                    &property.original_registry_value,
                    &property.original_display_value,
                )
            } else {
                (
                    &property.original_registry_value,
                    &property.original_display_value,
                    &property.applied_registry_value,
                    &property.applied_display_value,
                )
            };
            if !adapter_property_matches(prop, before_registry, before_display) {
                return Err("mock parameter conflict".into());
            }
            if let Some(display) = after_display {
                prop.display_value = Some(display.clone());
            }
            if let Some(registry) = after_registry {
                prop.registry_value = Some(registry.clone());
            }
            Ok(prop.registry_value.clone())
        }
    }

    struct TempDir(PathBuf);
    impl TempDir {
        fn new(name: &str) -> Self {
            let p = std::env::temp_dir().join(format!(
                "nexus_netopt_{name}_{}_{}",
                std::process::id(),
                SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_nanos()
            ));
            fs::create_dir_all(&p).unwrap();
            Self(p)
        }
    }
    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn network_optimizer_rejects_timeout_and_incomplete_output() {
        let output = |timed_out, stdout_truncated, stderr_truncated, exit_code| {
            crate::bounded_process::Output {
                exit_code: Some(exit_code),
                timed_out,
                stdout_truncated,
                stderr_truncated,
                stdout: b"synthetic".to_vec(),
                stderr: Vec::new(),
            }
        };
        assert!(network_process_output(output(true, false, false, 0)).is_err());
        assert!(network_process_output(output(false, true, false, 0)).is_err());
        assert!(network_process_output(output(false, false, true, 0)).is_err());
        assert!(network_process_output(output(false, false, false, 1)).is_err());
        assert_eq!(
            network_process_output(output(false, false, false, 0)).unwrap(),
            "synthetic"
        );
    }

    #[test]
    fn network_optimizer_rejects_legacy_and_conflict_before_mutation() {
        let dir = TempDir::new("provenance");
        let path = dir.0.join("network_optimizer_backup.json");
        let backend = Arc::new(MockNetBackend::new());
        let manager = NetworkOptimizerManager::with_path_and_backend(path.clone(), backend.clone());
        let old = br#"{"version":1,"packet_priority":null,"adapters":{}}"#;
        fs::write(&path, old).unwrap();
        assert!(manager.set_packet_priority(false).is_err());
        assert_eq!(fs::read(&path).unwrap(), old);
        fs::remove_file(&path).unwrap();
        manager.set_packet_priority(true).unwrap();
        backend
            .mm_values
            .lock()
            .unwrap()
            .insert("SystemResponsiveness".into(), SavedRegDword::Present(37));
        assert!(
            manager
                .set_packet_priority(false)
                .unwrap_err()
                .contains("Конфликт")
        );
        assert_eq!(
            backend.read_mm_dword("NetworkThrottlingIndex").unwrap(),
            SavedRegDword::Present(u32::MAX)
        );
        assert_eq!(
            backend.read_mm_dword("SystemResponsiveness").unwrap(),
            SavedRegDword::Present(37)
        );
        assert!(manager.load_store().unwrap().packet_priority.is_some());
    }

    #[test]
    fn network_optimizer_failed_save_preserves_previous_journal() {
        let dir = TempDir::new("journal");
        let path = dir.0.join("network_optimizer_backup.json");
        let backend = Arc::new(MockNetBackend::new());
        let manager = NetworkOptimizerManager::with_path_and_backend(path.clone(), backend);
        manager.set_packet_priority(true).unwrap();
        let old = fs::read(&path).unwrap();
        let mut invalid = manager.load_store().unwrap();
        invalid
            .packet_priority
            .as_mut()
            .unwrap()
            .system_responsiveness = Some(SavedRegDword::Present(999));
        assert!(manager.save_store(&invalid).is_err());
        assert_eq!(fs::read(&path).unwrap(), old);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            let lock = fs::OpenOptions::new()
                .read(true)
                .share_mode(1)
                .open(&path)
                .unwrap();
            let mut valid = manager.load_store().unwrap();
            valid.packet_priority.as_mut().unwrap().captured_at = "different".into();
            assert!(manager.save_store(&valid).is_err());
            assert_eq!(fs::read(&path).unwrap(), old);
            drop(lock);
        }
    }

    #[test]
    fn packet_priority_saves_exact_original_values_distinguishes_absent_and_zero_and_restores() {
        let dir = TempDir::new("mm_restore");
        let backup_path = dir.0.join("network_optimizer_backup.json");
        let backend = Arc::new(MockNetBackend::new());

        // Нестандартные исходные значения: NetworkThrottlingIndex = 0 (НЕ Absent и НЕ 10!), SystemResponsiveness отсутствует (Absent!)
        backend.mm_values.lock().unwrap().insert(
            "NetworkThrottlingIndex".to_string(),
            SavedRegDword::Present(0),
        );

        let mgr =
            NetworkOptimizerManager::with_path_and_backend(backup_path.clone(), backend.clone());

        // Без резервной копии отключение НЕ должно придумывать 10 и 20!
        assert!(mgr.set_packet_priority(false).is_err());
        assert_eq!(
            backend.read_mm_dword("NetworkThrottlingIndex").unwrap(),
            SavedRegDword::Present(0)
        );

        // Включаем оптимизацию
        mgr.set_packet_priority(true).unwrap();
        assert!(mgr.get_packet_priority().unwrap());
        assert_eq!(
            backend.read_mm_dword("NetworkThrottlingIndex").unwrap(),
            SavedRegDword::Present(u32::MAX)
        );
        assert_eq!(
            backend.read_mm_dword("SystemResponsiveness").unwrap(),
            SavedRegDword::Present(0)
        );
        assert!(backup_path.exists());

        // Имитируем перезапуск приложения (новый менеджер читает файл с диска) и отключаем оптимизацию
        let mgr_restarted =
            NetworkOptimizerManager::with_path_and_backend(backup_path.clone(), backend.clone());
        mgr_restarted.set_packet_priority(false).unwrap();

        assert_eq!(
            backend.read_mm_dword("NetworkThrottlingIndex").unwrap(),
            SavedRegDword::Present(0),
            "Original 0 value must be restored instead of hardcoded 10"
        );
        assert_eq!(
            backend.read_mm_dword("SystemResponsiveness").unwrap(),
            SavedRegDword::Absent,
            "Originally absent parameter must be deleted instead of setting hardcoded 20"
        );
        assert!(!backup_path.exists());
    }

    #[test]
    fn packet_priority_rolls_back_on_partial_failure_and_preserves_backup() {
        let dir = TempDir::new("mm_partial");
        let backup_path = dir.0.join("network_optimizer_backup.json");
        let backend = Arc::new(MockNetBackend::new());
        backend.mm_values.lock().unwrap().insert(
            "NetworkThrottlingIndex".to_string(),
            SavedRegDword::Present(7),
        );
        backend.mm_values.lock().unwrap().insert(
            "SystemResponsiveness".to_string(),
            SavedRegDword::Present(15),
        );

        let mgr =
            NetworkOptimizerManager::with_path_and_backend(backup_path.clone(), backend.clone());

        // Ошибка записи SystemResponsiveness -> NetworkThrottlingIndex должен откатиться обратно на 7
        *backend.fail_mm_write.lock().unwrap() = Some("SystemResponsiveness".to_string());
        assert!(mgr.set_packet_priority(true).is_err());
        assert_eq!(
            backend.read_mm_dword("NetworkThrottlingIndex").unwrap(),
            SavedRegDword::Present(7)
        );
        assert!(!backup_path.exists());

        // Успешное включение -> частичный отказ при восстановлении -> резервная копия сохраняется для несброшенного поля
        *backend.fail_mm_write.lock().unwrap() = None;
        mgr.set_packet_priority(true).unwrap();

        *backend.fail_mm_write.lock().unwrap() = Some("SystemResponsiveness".to_string());
        let restore_err = mgr.set_packet_priority(false).unwrap_err();
        assert!(restore_err.contains("SystemResponsiveness"));
        assert_eq!(
            backend.read_mm_dword("NetworkThrottlingIndex").unwrap(),
            SavedRegDword::Present(7)
        );
        assert!(
            backup_path.exists(),
            "Partial restore failure must keep remaining backup"
        );

        // Повторное отключение после устранения ошибки корректно до-восстанавливает SystemResponsiveness = 15
        *backend.fail_mm_write.lock().unwrap() = None;
        mgr.set_packet_priority(false).unwrap();
        assert_eq!(
            backend.read_mm_dword("SystemResponsiveness").unwrap(),
            SavedRegDword::Present(15)
        );
        assert!(!backup_path.exists());
    }

    #[test]
    fn ethernet_tuning_backups_per_adapter_guid_rolls_back_partial_and_handles_removed_adapter() {
        let dir = TempDir::new("eth_backup");
        let backup_path = dir.0.join("network_optimizer_backup.json");
        let backend = Arc::new(MockNetBackend::new());

        let guid1 = "{AAAA1111-0000-0000-0000-000000000001}".to_string();
        let guid2 = "{BBBB2222-0000-0000-0000-000000000002}".to_string();
        *backend.adapters.lock().unwrap() = vec![
            LiveEthernetAdapter {
                interface_guid: guid1.clone(),
                name: "Gaming NIC".to_string(),
                interface_description: "Realtek PCIe 2.5GbE".to_string(),
                pnp_device_id: r"PCI\VEN_10EC&DEV_8125".to_string(),
                mac_address: "AA-BB-CC-DD-EE-01".to_string(),
                properties: vec![
                    LiveAdapterProperty {
                        registry_keyword: "*EEE".to_string(),
                        display_name: "Energy-Efficient Ethernet".to_string(),
                        display_value: Some("Enabled".to_string()),
                        registry_value: Some(vec!["1".to_string()]),
                        valid_display_values: vec!["Disabled".to_string(), "Enabled".to_string()],
                    },
                    LiveAdapterProperty {
                        registry_keyword: "*InterruptModeration".to_string(),
                        display_name: "Interrupt Moderation".to_string(),
                        display_value: Some("Extreme".to_string()),
                        registry_value: Some(vec!["3".to_string()]),
                        valid_display_values: vec![
                            "Disabled".to_string(),
                            "Low".to_string(),
                            "Extreme".to_string(),
                        ],
                    },
                ],
            },
            LiveEthernetAdapter {
                interface_guid: guid2.clone(),
                name: "USB Dongle".to_string(),
                interface_description: "ASIX USB Gigabit".to_string(),
                pnp_device_id: r"USB\VID_0B95".to_string(),
                mac_address: "AA-BB-CC-DD-EE-02".to_string(),
                properties: vec![LiveAdapterProperty {
                    registry_keyword: "*EEE".to_string(),
                    display_name: "EEE".to_string(),
                    display_value: Some("Enabled".to_string()),
                    registry_value: Some(vec!["1".to_string()]),
                    valid_display_values: vec!["Disabled".to_string(), "Enabled".to_string()],
                }],
            },
        ];

        let mgr =
            NetworkOptimizerManager::with_path_and_backend(backup_path.clone(), backend.clone());

        // 1. Частичный сбой на 2-м свойстве -> 1-е свойство должно откатиться на "Enabled"
        *backend.fail_prop_after_count.lock().unwrap() = Some(2);
        assert!(mgr.set_ethernet_tuned(true).is_err());
        assert_eq!(
            backend.adapters.lock().unwrap()[0].properties[0]
                .display_value
                .as_deref(),
            Some("Enabled"),
            "First applied property must roll back on partial tuning failure"
        );
        assert!(!backup_path.exists());

        // 2. Успешное применение обоих адаптеров (без вмешательства в прочие свойства)
        *backend.fail_prop_after_count.lock().unwrap() = None;
        mgr.set_ethernet_tuned(true).unwrap();
        assert!(mgr.get_ethernet_tuned().unwrap());
        assert_eq!(
            backend.adapters.lock().unwrap()[0].properties[1]
                .display_value
                .as_deref(),
            Some("Disabled")
        );

        // 3. Переименование первого адаптера и удаление второго (USB Dongle выдернут)
        {
            let mut ads = backend.adapters.lock().unwrap();
            ads[0].name = "Renamed Gaming LAN".to_string();
            ads.pop(); // Удаляем USB Dongle
        }

        // Отключение: первый адаптер восстанавливается в "Extreme" по GUID, второй сохраняет свой backup без паники
        let err = mgr.set_ethernet_tuned(false).unwrap_err();
        assert!(err.contains("USB Dongle"));
        assert_eq!(
            backend.adapters.lock().unwrap()[0].properties[0]
                .display_value
                .as_deref(),
            Some("Enabled")
        );
        assert_eq!(
            backend.adapters.lock().unwrap()[0].properties[1]
                .display_value
                .as_deref(),
            Some("Extreme"),
            "Must restore exact original 'Extreme' rather than hardcoded default"
        );

        // Первый адаптер уже удалён из резервной копии, остался только отсутствующий guid2
        let remaining_store = mgr.load_store().unwrap();
        assert!(!remaining_store.adapters.contains_key(&guid1));
        assert!(remaining_store.adapters.contains_key(&guid2));
    }
}
