mod verified_output;
mod windows_host;
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::cmp::Reverse;
use std::collections::VecDeque;
use std::collections::{BinaryHeap, HashMap, HashSet};
use std::io::BufReader;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpStream, UdpSocket};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};
use sysinfo::{Disks, Networks, System};
mod app_manager;
mod archive;
mod aurora_core;
mod bounded_process;
#[cfg(windows)]
mod services_manager;
use aurora_core::{
    contracts::{
        Category as CoreCategory, Error as CoreError, Kind as CoreKind, Outcome as CoreOutcome,
    },
    operations::{Done as CoreDone, Failure as CoreFailure, Ticket as CoreTicket},
};
#[cfg(windows)]
mod cleanup_center;
mod cleanup_fs;
mod drop_server;
mod gpu_fallback;
mod hwmon_diagnostics;
mod hwmon_protocol;
mod net_monitor;
mod net_optimizer;
mod network_intelligence;
#[cfg(windows)]
mod network_journal;
mod power_manager;
mod process_intelligence;
mod process_io;
mod process_labels;
mod profile;
mod scripts;
mod settings;
mod startup;
mod storage_index;
mod storage_intelligence;
mod storage_smart;
mod system_diagnostics;
mod telemetry;
mod toolbox;

use tauri::{Emitter, Manager, State};

#[cfg(target_os = "windows")]
use std::os::windows::process::CommandExt;

#[cfg(target_os = "windows")]
use winreg::RegKey;
#[cfg(target_os = "windows")]
use winreg::enums::*;

#[cfg(target_os = "windows")]
const CREATE_NO_WINDOW: u32 = 0x08000000;

const NEXUS_DISABLED_REG_BASE: &str = r"Software\Nexus\DisabledStartup";
const RUN_KEY_PATH: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const RUN_WOW64_KEY_PATH: &str = r"Software\WOW6432Node\Microsoft\Windows\CurrentVersion\Run";

// Структура данных телеметрии Dashboard
#[derive(Serialize)]
pub struct SystemMetrics {
    pub cpu_usage: Option<f32>,
    pub ram_used_gb: f32,
    pub ram_total_gb: f32,
    pub ram_percentage: f32,
    pub swap_used_gb: f32,
    pub swap_total_gb: f32,
    pub disk_free_gb: u64,
    pub disk_total_gb: u64,
    pub net_rx_kbps: f32,
    pub net_tx_kbps: f32,
    pub net_ping_ms: Option<u32>,
    pub net_ping_method: String,
    net_ping_sample: Option<ExternalRtt>,
}

// Структура записи автозагрузки Windows
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct StartupItem {
    pub id: String,         // уникальный хэш или составной ключ
    pub name: String,       // имя программы
    pub command: String,    // исходная команда запуска / путь
    pub clean_path: String, // очищенный путь до .exe / ярлыка
    pub location: String,   // "HKCU (Реестр)", "HKLM (Система)", "Папка Автозагрузка"
    pub enabled: bool,      // активна ли запись
    pub file_exists: bool,  // существует ли физический файл на диске
    pub phantom: bool,      // ключ StartupApproved без живой программы
}

// Структуры модуля Storage Analyzer (Анализатор накопителей)
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct FileEntry {
    pub path: String,
    pub name: String,
    pub size_bytes: u64,
    pub extension: String,
    pub app_label: String,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct FolderNode {
    pub name: String,
    pub path: String,
    pub size_bytes: u64,
    pub children: Vec<FolderNode>, // топ-10 крупнейших вложенных папок для Treemap
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct ScanResult {
    pub target_path: String,
    pub total_scanned_bytes: u64,
    pub total_files_count: u64,
    pub root_node: FolderNode,
    pub top_files: Vec<FileEntry>, // ТОП-100 самых больших файлов
    pub category_sizes: Vec<(String, u64)>, // ("Видео", 12345678), ("Игры и софт", ...)
    #[serde(default)]
    pub scan_id: u64,
    #[serde(default)]
    pub skipped_dirs_count: u64,
    #[serde(default)]
    pub access_denied_count: u64,
    #[serde(default)]
    pub skipped_files_count: u64,
    #[serde(default)]
    pub is_partial: bool,
    #[serde(default)]
    pub skipped_samples: Vec<String>,
    #[serde(default)]
    pub total_dirs_count: u64,
    #[serde(default)]
    pub excluded_count: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diagnostics: Option<StorageScanDiagnostics>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct StorageScanDiagnostics {
    elapsed_ms: f64,
    enumeration_worker_ms: f64,
    metadata_worker_ms: f64,
    counting_worker_ms: f64,
    aggregation_worker_ms: f64,
    tree_worker_ms: f64,
    finalize_ms: f64,
    serialization_sample_ms: f64,
    json_bytes: usize,
}

// Структуры модуля Hardware Monitor (Мониторинг железа через LibreHardwareMonitor sidecar)
#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct CoreTemp {
    pub name: String,
    pub temp_c: f32,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug)]
#[serde(rename_all = "snake_case")]
pub enum CpuPackageUnavailable {
    PawnioNotInstalled,
    PawnioAccessDenied,
    PawnioBlocked,
    PawnioDeviceUnavailable,
    SensorNoReading,
    #[serde(other)]
    Unknown,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct CpuTelemetry {
    pub name: String,
    pub package_temp_c: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub package_temp_sensor: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub package_temp_unavailable: Option<CpuPackageUnavailable>,
    pub max_core_temp_c: Option<f32>,
    pub avg_clock_mhz: Option<f32>,
    pub power_watts: Option<f32>,
    pub voltage_v: Option<f32>,
    pub core_temps: Vec<CoreTemp>,
    #[serde(default)]
    pub usage_percent: Option<f32>,
    #[serde(default)]
    pub base_clock_mhz: Option<f32>,
    #[serde(default)]
    pub physical_cores: u32,
    #[serde(default)]
    pub logical_cores: u32,
    #[serde(default)]
    pub core_loads: Vec<f32>,
    #[serde(default)]
    pub hvci_enabled: bool,
}

fn validate_cpu_package(cpu: &mut CpuTelemetry) {
    let named_package = cpu.package_temp_sensor.as_deref().is_some_and(|sensor| {
        sensor.eq_ignore_ascii_case("CPU Package") || sensor.eq_ignore_ascii_case("Package")
    });
    if !named_package || !cpu.package_temp_c.is_some_and(f32::is_finite) {
        cpu.package_temp_c = None;
        cpu.package_temp_sensor = None;
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct GpuTelemetry {
    pub name: String,
    pub core_temp_c: Option<f32>,
    pub hotspot_temp_c: Option<f32>,
    pub memory_temp_c: Option<f32>,
    pub core_clock_mhz: Option<f32>,
    pub memory_clock_mhz: Option<f32>,
    pub fan_rpm: Option<f32>,
    pub fan_percent: Option<f32>,
    pub power_watts: Option<f32>,
    pub voltage_v: Option<f32>,
    #[serde(default)]
    pub load_percent: Option<f32>,
    #[serde(default)]
    pub vendor: String,
    #[serde(default)]
    pub vram_used_mb: Option<f32>,
    #[serde(default)]
    pub vram_total_mb: Option<f32>,
    #[serde(default)]
    pub vram_used_percent: Option<f32>,
    #[serde(default)]
    pub d3d_shared_mb: Option<f32>,
    #[serde(default)]
    pub memory_controller_load_percent: Option<f32>,
    #[serde(default)]
    pub video_engine_load_percent: Option<f32>,
    #[serde(default)]
    pub power_limit_percent: Option<f32>,
    #[serde(default)]
    pub pcie_rx_mb_s: Option<f32>,
    #[serde(default)]
    pub pcie_tx_mb_s: Option<f32>,
    #[serde(default)]
    pub fans: Vec<FanSensorItem>,
    #[serde(default)]
    pub telemetry_source: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct FanSensorItem {
    pub name: String,
    pub rpm: f32,
    pub percent: Option<f32>,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct TempSensorItem {
    pub name: String,
    pub temp_c: f32,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct StorageTempItem {
    pub name: String,
    pub temp_c: Option<f32>,
    pub used_percent: Option<f32>,
    #[serde(default)]
    pub device_id: Option<u32>,
    #[serde(default)]
    pub temperature_kind: Option<String>,
    #[serde(default)]
    pub temperature_source: Option<String>,
    #[serde(default)]
    pub temperature_channels: Vec<StorageTemperatureChannel>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct StorageTemperatureChannel {
    pub index: u32,
    pub name: String,
    pub kind: String,
    pub temp_c: f32,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct HardwareTelemetry {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sidecar_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub libre_version: Option<String>,
    pub is_admin: bool,
    pub sidecar_online: bool,
    pub timestamp_ms: u64,
    #[serde(default)]
    pub protocol_version: u32,
    #[serde(default)]
    pub sample_sequence: u64,
    #[serde(default)]
    pub partial: bool,
    #[serde(default)]
    pub generation: u64,
    #[serde(default)]
    pub telemetry_stale: bool,
    #[serde(default)]
    pub sample_age_ms: Option<u64>,
    pub cpu: CpuTelemetry,
    pub gpus: Vec<GpuTelemetry>,
    pub motherboard_name: String,
    pub motherboard_temps: Vec<TempSensorItem>,
    pub system_fans: Vec<FanSensorItem>,
    pub storage_temps: Vec<StorageTempItem>,
}

// Структура процесса модуля Process Explorer
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct ProcessItem {
    pub has_main_window: bool,
    pub pid: u32,
    pub parent_pid: Option<u32>,
    pub name: String,
    pub exe_path: String,
    pub cpu_usage: Option<f32>, // доля всей доступной мощности CPU между двумя замерами
    pub memory_mb: f64,         // занятая память в МБ
    pub disk_read_bytes_sec: f64,
    pub disk_write_bytes_sec: f64,
    disk_status: process_io::Status,
    #[serde(skip_serializing_if = "Option::is_none")]
    disk_error_code: Option<u32>,
    pub run_time_sec: u64,
    pub start_time: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub creation_filetime: Option<String>,
    pub thread_count: Option<u32>,
    pub handle_count: Option<u32>,
    pub status: String,
}

#[derive(Serialize, Clone, Debug)]
pub struct ProcessDetails {
    pub pid: u32,
    pub parent_pid: Option<u32>,
    pub parent_name: Option<String>,
    pub name: String,
    pub exe_path: String,
    pub command_line: String,
    pub working_dir: String,
    pub inspection_note: Option<String>,
    pub status: String,
    pub cpu_usage: f32,
    pub memory_mb: f64,
    pub virtual_memory_mb: f64,
    pub run_time_sec: u64,
    pub start_time: u64,
    pub thread_count: Option<u32>,
    pub handle_count: Option<u32>,
    pub child_count: usize,
    pub total_descendants: usize,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct NetworkConnection {
    pub protocol: String,
    pub local_addr: String,
    pub remote_addr: String,
    pub state: String,
    pub pid: u32,
    pub process_name: String,
    pub icon_base64: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct DriveVolumeInfo {
    pub mount_point: String,
    pub total_bytes: u64,
    pub available_bytes: u64,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum HwmonStatus {
    Ready,
    Restarting,
    DriverBlocked,
    Offline,
}

impl HwmonStatus {
    fn log_name(self) -> &'static str {
        match self {
            Self::Ready => "ready",
            Self::Restarting => "restarting",
            Self::DriverBlocked => "driver_blocked",
            Self::Offline => "offline",
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct HwmonStatusResponse {
    pub generation: u64,
    pub status: HwmonStatus,
    pub restart_count: u32,
    pub last_error: Option<String>,
    pub telemetry_stale: bool,
    pub sample_age_ms: Option<u64>,
}

const HWMON_STARTUP_GRACE: Duration = Duration::from_secs(12);
const HWMON_STALE_THRESHOLD: Duration = Duration::from_secs(5);
const HWMON_HEARTBEAT_TIMEOUT: Duration = Duration::from_secs(10);
const HWMON_MAX_AUTO_RESTARTS: u32 = 5;
const HWMON_STABLE_RUN: Duration = Duration::from_secs(30);
static HWMON_LIFECYCLE: Mutex<()> = Mutex::new(());

pub struct HwmonWatchdogState {
    pub status: HwmonStatus,
    pub restart_count: u32,
    pub last_error: Option<String>,
    spawn_failure: Option<hwmon_diagnostics::Failure>,
    last_failure: Option<hwmon_diagnostics::Failure>,
    malformed_sample: bool,
    stream_closed: bool,
    last_sequence: u64,
    last_timestamp_ms: u64,
    ready_since: Option<Instant>,
    generation: u64,
    pub manual_restart_in_progress: bool,
    pub shutdown_requested: bool,
    pub initial_spawn_attempted: bool,
    pub auto_restarts_exhausted: bool,
    pub last_spawn_at: Option<Instant>,
    pub last_sample_at: Option<Instant>,
}

impl Default for HwmonWatchdogState {
    fn default() -> Self {
        Self {
            status: HwmonStatus::Offline,
            restart_count: 0,
            last_error: None,
            spawn_failure: None,
            last_failure: None,
            malformed_sample: false,
            stream_closed: false,
            last_sequence: 0,
            last_timestamp_ms: 0,
            ready_since: None,
            generation: 0,
            manual_restart_in_progress: false,
            shutdown_requested: false,
            initial_spawn_attempted: false,
            auto_restarts_exhausted: false,
            last_spawn_at: None,
            last_sample_at: None,
        }
    }
}

struct ActiveStorageScan {
    scan_id: u64,
    target_path: String,
    cancel_token: Arc<AtomicBool>,
}

pub struct ScanOperationGuard {
    coordinator: Arc<StorageScanCoordinator>,
    pub scan_id: u64,
    pub cancel_token: Arc<AtomicBool>,
}

impl Drop for ScanOperationGuard {
    fn drop(&mut self) {
        self.coordinator.release_scan(self.scan_id);
    }
}

pub struct StorageScanCoordinator {
    next_scan_id: AtomicU64,
    active: Mutex<Option<ActiveStorageScan>>,
    indexes: Mutex<VecDeque<(u64, Arc<storage_index::StorageIndex>)>>,
}

fn same_storage_target(a: &Path, b: &Path) -> bool {
    let mut left = a.components();
    let mut right = b.components();
    loop {
        match (left.next(), right.next()) {
            (None, None) => return true,
            (Some(x), Some(y)) if x.as_os_str().eq_ignore_ascii_case(y.as_os_str()) => (),
            _ => return false,
        }
    }
}

impl StorageScanCoordinator {
    pub fn new() -> Self {
        Self {
            next_scan_id: AtomicU64::new(1),
            active: Mutex::new(None),
            indexes: Mutex::new(VecDeque::new()),
        }
    }

    /// Регистрирует новую операцию сканирования с уникальным scan_id и изолированным токеном отмены.
    /// Если предыдущее сканирование ещё не завершилось, помечает его токен как отменённый —
    /// новое сканирование никогда не может случайно сбросить флаг отмены старого.
    #[cfg(test)]
    pub fn begin_scan(self: &Arc<Self>, target_path: String) -> ScanOperationGuard {
        self.begin_scan_with_token(target_path, Arc::new(AtomicBool::new(false)))
    }

    fn begin_scan_with_token(
        self: &Arc<Self>,
        target_path: String,
        cancel_token: Arc<AtomicBool>,
    ) -> ScanOperationGuard {
        let scan_id = self.next_scan_id.fetch_add(1, Ordering::SeqCst);
        if let Ok(mut guard) = self.active.lock() {
            if let Some(prev) = guard.take() {
                prev.cancel_token.store(true, Ordering::SeqCst);
            }
            *guard = Some(ActiveStorageScan {
                scan_id,
                target_path: target_path.clone(),
                cancel_token: Arc::clone(&cancel_token),
            });
        }
        if let Ok(mut indexes) = self.indexes.lock() {
            indexes.retain(|(_, index)| !same_storage_target(&index.path, Path::new(&target_path)));
        }
        ScanOperationGuard {
            coordinator: Arc::clone(self),
            scan_id,
            cancel_token,
        }
    }

    pub fn release_scan(&self, scan_id: u64) {
        if let Ok(mut guard) = self.active.lock() {
            if guard
                .as_ref()
                .is_some_and(|active| active.scan_id == scan_id)
            {
                *guard = None;
            }
        }
    }

    pub fn cancel_scan(&self, scan_id: Option<u64>) -> bool {
        if let Ok(guard) = self.active.lock() {
            if let Some(ref active) = *guard {
                if scan_id.is_none_or(|target_id| target_id == active.scan_id) {
                    active.cancel_token.store(true, Ordering::SeqCst);
                    return true;
                }
            }
        }
        false
    }

    fn store_index(&self, id: u64, index: storage_index::StorageIndex) -> Result<(), String> {
        let active = self
            .active
            .lock()
            .map_err(|_| "Состояние сканера недоступно")?;
        if !active
            .as_ref()
            .is_some_and(|scan| scan.scan_id == id && !scan.cancel_token.load(Ordering::SeqCst))
        {
            return Err("SCAN_CANCELLED".into());
        }
        let mut indexes = self
            .indexes
            .lock()
            .map_err(|_| "Индекс сканирования недоступен")?;
        indexes.retain(|(_, old)| !same_storage_target(&old.path, &index.path));
        indexes.push_back((id, Arc::new(index)));
        while indexes.len() > 2 {
            indexes.pop_front();
        }
        Ok(())
    }

    fn index(&self, id: u64) -> Result<Arc<storage_index::StorageIndex>, String> {
        let indexes = self
            .indexes
            .lock()
            .map_err(|_| "Индекс сканирования недоступен")?;
        indexes
            .iter()
            .find(|(scan_id, _)| *scan_id == id)
            .map(|(_, index)| Arc::clone(index))
            .ok_or_else(|| "Снимок устарел. Просканируйте том повторно.".into())
    }

    fn index_is_current(&self, id: u64) -> bool {
        self.indexes
            .lock()
            .is_ok_and(|indexes| indexes.iter().any(|(scan_id, _)| *scan_id == id))
    }

    pub fn active_scan_snapshot(&self) -> Option<(u64, String)> {
        self.active
            .lock()
            .ok()
            .and_then(|g| g.as_ref().map(|a| (a.scan_id, a.target_path.clone())))
    }
}

// Хранилище состояния приложения
pub struct AppState {
    pub sys: Arc<Mutex<System>>,
    pub networks: Arc<Mutex<Networks>>,
    pub networks_last_refresh: Arc<Mutex<Option<Instant>>>,
    pub disk_space: Arc<Mutex<(u64, u64)>>,
    process_io_sample: Arc<Mutex<process_io::History>>,
    process_intelligence: Arc<process_intelligence::ProcessIntelligence>,
    pub pid_cache: Arc<Mutex<HashMap<u32, (String, String)>>>,
    pub hw_telemetry: Arc<Mutex<Option<HardwareTelemetry>>>,
    pub hw_sidecar_child: Arc<Mutex<Option<Child>>>,
    pub hwmon_watchdog: Arc<Mutex<HwmonWatchdogState>>,
    pub storage_scanner: Arc<StorageScanCoordinator>,
    pub power_timer: Arc<power_manager::PowerTimerManager>,
    pub net_optimizer: Arc<net_optimizer::NetworkOptimizerManager>,
    icon_cache: Arc<Mutex<ProcessIconCache>>,
    pub drop_hub: Arc<drop_server::DropHub>,
    pub tray_ping_item: Mutex<Option<tauri::menu::MenuItem<tauri::Wry>>>,
    pub history_buffer: Arc<RwLock<VecDeque<telemetry::TelemetrySnapshot>>>,
    pub gpu_pdh: Arc<Mutex<gpu_fallback::GpuPdhSampler>>,
    pub net_monitor: Arc<Mutex<net_monitor::NetworkMonitorState>>,
}

impl Drop for AppState {
    fn drop(&mut self) {
        if let Ok(mut wd) = self.hwmon_watchdog.lock() {
            wd.shutdown_requested = true;
        }
        terminate_sidecar_child(&self.hw_sidecar_child);
    }
}

fn normalize_sidecar_path(cand: &Path) -> Option<PathBuf> {
    if !cand.is_file() {
        return None;
    }
    let abs = std::fs::canonicalize(cand)
        .or_else(|_| std::env::current_dir().map(|cwd| cwd.join(cand)))
        .ok()?;
    let raw = abs.to_string_lossy();
    let stripped = raw.strip_prefix(r"\\?\").unwrap_or(&raw);
    Some(PathBuf::from(stripped))
}

fn find_hwmon_sidecar_exe() -> Option<PathBuf> {
    // The installed application may be elevated. Only its own bundled
    // helper is eligible in production, regardless of the working directory.
    let exe = std::env::current_exe().ok()?;
    let mut resources = exe.parent()?;
    if cfg!(debug_assertions) && resources.file_name().is_some_and(|name| name == "deps") {
        resources = resources.parent()?;
    }
    normalize_sidecar_path(&resources.join("hwmon").join("aurora-hwmon.exe"))
}

fn terminate_sidecar_child(child_holder: &Mutex<Option<Child>>) {
    let Ok(_lifecycle) = HWMON_LIFECYCLE.lock() else {
        return;
    };
    let taken = child_holder.lock().ok().and_then(|mut guard| guard.take());
    if let Some(mut child) = taken {
        let result = stop_sidecar_process(&mut child);
        let code = match &result {
            Ok(status) => status.code().map(|code| code as u32),
            Err(error) => error.raw_os_error().map(|code| code as u32),
        };
        let stage = if result.is_ok() {
            "shutdown"
        } else {
            "shutdown_unverified"
        };
        hwmon_diagnostics::record(stage, "offline", 0, 0, code);
        if result.is_err()
            && let Ok(mut holder) = child_holder.lock()
        {
            *holder = Some(child);
        }
    }
}

fn stop_sidecar_process(child: &mut Child) -> std::io::Result<std::process::ExitStatus> {
    drop(child.stdin.take());
    hwmon_protocol::stop_process(child, std::thread::sleep)
}

fn stop_hwmon_child(
    holder: &Mutex<Option<Child>>,
    child: Option<Child>,
    watchdog: &Mutex<HwmonWatchdogState>,
    generation: u64,
) -> Result<(), String> {
    let Some(mut child) = child else {
        return Ok(());
    };
    if let Err(error) = stop_sidecar_process(&mut child) {
        if let Ok(mut holder) = holder.lock() {
            *holder = Some(child);
        }
        let mut failure = hwmon_diagnostics::Failure::from_code(
            "shutdown_unverified",
            error.raw_os_error(),
            false,
        );
        failure.reason = "Завершение прежнего процесса Sidecar не подтверждено";
        failure.permanent = true;
        hwmon_diagnostics::record(failure.stage, "offline", generation, 0, failure.code);
        if let Ok(mut wd) = watchdog.lock()
            && wd.generation == generation
        {
            wd.last_failure = Some(failure);
            wd.spawn_failure = Some(failure);
            wd.last_error = Some(failure.message());
            wd.status = HwmonStatus::Offline;
            wd.auto_restarts_exhausted = true;
        }
        return Err(failure.message());
    }
    Ok(())
}

fn check_sidecar_child_live(
    child_holder: &Mutex<Option<Child>>,
    consume_exit: bool,
) -> (bool, Option<Option<i32>>) {
    let Ok(mut guard) = child_holder.lock() else {
        return (false, None);
    };
    match guard.as_mut() {
        Some(child) => match child.try_wait() {
            Ok(Some(status)) => {
                if consume_exit {
                    let _ = guard.take();
                }
                (false, Some(status.code()))
            }
            Ok(None) => (true, None),
            // Retain the handle when process state cannot be verified.
            Err(_) => (false, None),
        },
        None => (false, None),
    }
}

fn compute_hwmon_staleness(
    wd: &HwmonWatchdogState,
    has_live_child: bool,
    now: Instant,
) -> (bool, Option<u64>) {
    let sample_age_ms = wd
        .last_sample_at
        .map(|at| now.saturating_duration_since(at).as_millis() as u64);
    let stale = match sample_age_ms {
        Some(age) => {
            wd.stream_closed || !has_live_child || age >= HWMON_STALE_THRESHOLD.as_millis() as u64
        }
        None => false,
    };
    (stale, sample_age_ms)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HwmonWatchdogAction {
    Idle,
    ExitThread,
    StopWithFailure {
        kill_hung_child: bool,
        driver_blocked: bool,
    },
    RestartAfterBackoff {
        delay_secs: u64,
        kill_hung_child: bool,
    },
}

fn evaluate_hwmon_watchdog_step(
    wd: &mut HwmonWatchdogState,
    child_alive: bool,
    exit_status: Option<Option<i32>>,
    now: Instant,
) -> HwmonWatchdogAction {
    if wd.shutdown_requested {
        return HwmonWatchdogAction::ExitThread;
    }
    if wd.manual_restart_in_progress {
        return HwmonWatchdogAction::Idle;
    }

    let failure = if child_alive {
        if wd.stream_closed {
            Some((
                true,
                hwmon_diagnostics::Failure::new(
                    "telemetry_pipe",
                    "Поток телеметрии Sidecar завершён или повреждён",
                ),
            ))
        } else if wd
            .last_sample_at
            .is_some_and(|at| now.saturating_duration_since(at) >= HWMON_HEARTBEAT_TIMEOUT)
        {
            Some((
                true,
                hwmon_diagnostics::Failure::new(
                    if wd.malformed_sample {
                        "heartbeat_protocol"
                    } else {
                        "heartbeat_timeout"
                    },
                    if wd.malformed_sample {
                        "Служба присылает некорректные снимки вместо свежей телеметрии"
                    } else {
                        "Служба датчиков перестала присылать телеметрию"
                    },
                ),
            ))
        } else if wd.last_sample_at.is_none()
            && wd
                .last_spawn_at
                .is_some_and(|at| now.saturating_duration_since(at) >= HWMON_STARTUP_GRACE)
        {
            Some((
                true,
                hwmon_diagnostics::Failure::new(
                    if wd.malformed_sample {
                        "startup_protocol"
                    } else {
                        "startup_timeout"
                    },
                    if wd.malformed_sample {
                        "Служба не прошла проверку формата первого снимка"
                    } else {
                        "Служба не прислала первый снимок телеметрии"
                    },
                ),
            ))
        } else {
            None
        }
    } else if let Some(code) = exit_status {
        let ready = wd.last_sample_at.is_some();
        let stage = if ready {
            "heartbeat_exit"
        } else {
            "startup_exit"
        };
        Some((
            false,
            hwmon_diagnostics::Failure::from_code(stage, code, ready),
        ))
    } else if wd.initial_spawn_attempted
        && !wd.auto_restarts_exhausted
        && (wd.spawn_failure.is_some()
            || wd.last_error.is_some()
            || wd
                .last_spawn_at
                .is_none_or(|at| now.saturating_duration_since(at) >= HWMON_STARTUP_GRACE))
    {
        Some((
            false,
            wd.spawn_failure.unwrap_or_else(|| {
                hwmon_diagnostics::Failure::new(
                    "startup_missing",
                    "Процесс службы датчиков не запущен",
                )
            }),
        ))
    } else {
        None
    };

    let Some((kill_hung_child, failure)) = failure else {
        return HwmonWatchdogAction::Idle;
    };
    wd.last_failure = Some(failure);
    let reason = failure.message();

    if failure.permanent {
        wd.auto_restarts_exhausted = true;
        wd.status = if failure.driver_blocked {
            HwmonStatus::DriverBlocked
        } else {
            HwmonStatus::Offline
        };
        wd.last_error = Some(reason);
        return HwmonWatchdogAction::StopWithFailure {
            kill_hung_child,
            driver_blocked: failure.driver_blocked,
        };
    }

    if wd.restart_count < HWMON_MAX_AUTO_RESTARTS {
        const BACKOFF_SECS: [u64; 5] = [1, 3, 5, 10, 10];
        let delay_secs = BACKOFF_SECS[wd.restart_count as usize];
        wd.restart_count += 1;
        wd.status = HwmonStatus::Restarting;
        wd.last_error = Some(reason);
        HwmonWatchdogAction::RestartAfterBackoff {
            delay_secs,
            kill_hung_child,
        }
    } else {
        wd.auto_restarts_exhausted = true;
        wd.status = HwmonStatus::Offline;
        wd.last_error = Some(format!(
            "Служба датчиков остановлена после 5 повторов. Последняя ошибка: {reason}"
        ));
        HwmonWatchdogAction::StopWithFailure {
            kill_hung_child,
            driver_blocked: false,
        }
    }
}

fn spawn_hwmon_sidecar(
    telemetry_cache: Arc<Mutex<Option<HardwareTelemetry>>>,
    child_holder: Arc<Mutex<Option<Child>>>,
    watchdog_state: Arc<Mutex<HwmonWatchdogState>>,
    expected_generation: u64,
) -> Result<(), String> {
    let _lifecycle = HWMON_LIFECYCLE
        .lock()
        .map_err(|_| "Недоступен запуск службы датчиков")?;
    let (generation, previous) = {
        let mut wd = watchdog_state
            .lock()
            .map_err(|_| "Недоступно состояние службы датчиков")?;
        if !accepts_hwmon_generation(&wd, expected_generation) {
            return Err("Запуск службы датчиков отменён".to_string());
        }
        let previous = child_holder
            .lock()
            .map_err(|_| "Недоступен процесс службы датчиков")?
            .take();
        advance_hwmon_generation(&mut wd);
        wd.initial_spawn_attempted = true;
        wd.status = HwmonStatus::Restarting;
        wd.last_spawn_at = None;
        wd.last_sample_at = None;
        wd.ready_since = None;
        wd.spawn_failure = None;
        wd.malformed_sample = false;
        (wd.generation, previous)
    };
    stop_hwmon_child(&child_holder, previous, &watchdog_state, generation)?;

    #[cfg(windows)]
    if let Err(reason) = allow_hwmon_token(
        windows_host::process_token_elevation()
            .map_err(|_| "Не удалось проверить полномочия процесса AURORA."),
    ) {
        let mut failure = hwmon_diagnostics::Failure::new("trust", reason);
        failure.permanent = true;
        return Err(set_hwmon_launch_failure(
            &watchdog_state,
            generation,
            failure,
        ));
    }

    let Some(exe_path) = find_hwmon_sidecar_exe() else {
        let mut failure = hwmon_diagnostics::Failure::new(
            "locate",
            "Комплект службы датчиков отсутствует. Пересоберите или восстановите каталог hwmon",
        );
        failure.permanent = true;
        return Err(set_hwmon_launch_failure(
            &watchdog_state,
            generation,
            failure,
        ));
    };

    let mut cmd = Command::new(&exe_path);
    if let Some(parent_dir) = exe_path.parent() {
        if !parent_dir.as_os_str().is_empty() && parent_dir.is_dir() {
            cmd.current_dir(parent_dir);
        }
    }
    cmd.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .env("DOTNET_DISABLE_GUI_ERRORS", "1");

    #[cfg(target_os = "windows")]
    cmd.creation_flags(CREATE_NO_WINDOW);

    let mut child = cmd.spawn().map_err(|e| {
        set_hwmon_launch_failure(
            &watchdog_state,
            generation,
            hwmon_diagnostics::Failure::from_code("spawn", e.raw_os_error(), false),
        )
    })?;

    let Some(stdout) = child.stdout.take() else {
        let _ = stop_hwmon_child(&child_holder, Some(child), &watchdog_state, generation);
        return Err(set_hwmon_launch_failure(
            &watchdog_state,
            generation,
            hwmon_diagnostics::Failure::new("pipe", "Не удалось подключиться к потоку телеметрии"),
        ));
    };
    let stderr_opt = child.stderr.take();

    let mut candidate = Some(child);
    if let Ok(mut wd) = watchdog_state.lock()
        && accepts_hwmon_generation(&wd, generation)
        && let Ok(mut guard) = child_holder.lock()
    {
        *guard = candidate.take();
        wd.last_spawn_at = Some(Instant::now());
        hwmon_diagnostics::record(
            "spawned",
            wd.status.log_name(),
            generation,
            wd.restart_count,
            None,
        );
    }
    if candidate.is_some() {
        let _ = stop_hwmon_child(&child_holder, candidate, &watchdog_state, generation);
        return Err("Запуск службы датчиков отменён".into());
    }

    if let Some(stderr) = stderr_opt {
        let wd_stderr = Arc::clone(&watchdog_state);
        std::thread::spawn(move || {
            let mut reader = BufReader::new(stderr);
            let mut frame = Vec::new();
            while let Ok(true) = hwmon_protocol::read_frame(&mut reader, &mut frame, 4096) {
                let Ok(line) = std::str::from_utf8(&frame) else {
                    continue;
                };
                let Some((stage, code)) = hwmon_diagnostics::managed_diagnostic(line.trim()) else {
                    continue;
                };
                if let Ok(wd) = wd_stderr.lock() {
                    if !accepts_hwmon_generation(&wd, generation) {
                        break;
                    }
                    hwmon_diagnostics::record(
                        stage,
                        wd.status.log_name(),
                        generation,
                        wd.restart_count,
                        Some(code),
                    );
                }
            }
        });
    }

    let wd_stdout = Arc::clone(&watchdog_state);
    std::thread::spawn(move || {
        let mut reader = BufReader::new(stdout);
        let mut frame = Vec::new();
        while let Ok(true) =
            hwmon_protocol::read_frame(&mut reader, &mut frame, hwmon_protocol::MAX_FRAME)
        {
            let parsed = std::str::from_utf8(&frame)
                .ok()
                .and_then(parse_hwmon_sample);
            let Ok(mut wd) = wd_stdout.lock() else { return };
            if !accepts_hwmon_generation(&wd, generation) {
                return;
            }
            let now_ms = aurora_core::contracts::now();
            if let Some(mut sample) = parsed.filter(|p| valid_hwmon_observation(&wd, p, now_ms)) {
                if let Ok(mut cache) = telemetry_cache.lock() {
                    sample.generation = generation;
                    wd.last_sequence = sample.sample_sequence;
                    wd.last_timestamp_ms = sample.timestamp_ms;
                    let observed_age = now_ms.saturating_sub(sample.timestamp_ms);
                    *cache = Some(sample);
                    if accept_hwmon_observed_sample(&mut wd, Instant::now(), observed_age) {
                        hwmon_diagnostics::record(
                            "ready",
                            wd.status.log_name(),
                            generation,
                            wd.restart_count,
                            None,
                        );
                    }
                }
            } else if !wd.malformed_sample {
                wd.malformed_sample = true;
                hwmon_diagnostics::record(
                    "malformed_sample",
                    wd.status.log_name(),
                    generation,
                    wd.restart_count,
                    None,
                );
            }
        }
        if let Ok(mut wd) = wd_stdout.lock()
            && accepts_hwmon_generation(&wd, generation)
        {
            wd.stream_closed = true;
        }
    });

    Ok(())
}

fn set_hwmon_launch_failure(
    watchdog: &Mutex<HwmonWatchdogState>,
    generation: u64,
    failure: hwmon_diagnostics::Failure,
) -> String {
    let message = failure.message();
    if let Ok(mut wd) = watchdog.lock()
        && accepts_hwmon_generation(&wd, generation)
    {
        wd.spawn_failure = Some(failure);
        wd.last_error = Some(message.clone());
    }
    message
}

fn parse_hwmon_sample(line: &str) -> Option<HardwareTelemetry> {
    let mut sample = serde_json::from_str::<HardwareTelemetry>(line).ok()?;
    if !sample.sidecar_online
        || sample.timestamp_ms == 0
        || sample.protocol_version != 1
        || sample.sample_sequence == 0
        || !hwmon_protocol::bounded_collections(&sample)
    {
        return None;
    }
    validate_cpu_package(&mut sample.cpu);
    sample.telemetry_stale = false;
    sample.sample_age_ms = Some(0);
    Some(sample)
}

fn valid_hwmon_observation(
    wd: &HwmonWatchdogState,
    sample: &HardwareTelemetry,
    now_ms: u64,
) -> bool {
    sample.sample_sequence > wd.last_sequence
        && sample.timestamp_ms > wd.last_timestamp_ms
        && sample.timestamp_ms <= now_ms.saturating_add(1_000)
        && now_ms.saturating_sub(sample.timestamp_ms) < HWMON_STALE_THRESHOLD.as_millis() as u64
}

fn advance_hwmon_generation(wd: &mut HwmonWatchdogState) {
    wd.generation += 1;
    wd.last_sample_at = None;
    wd.ready_since = None;
    wd.last_sequence = 0;
    wd.last_timestamp_ms = 0;
    wd.stream_closed = false;
}

fn hwmon_current_generation(
    wd: &HwmonWatchdogState,
    cache: &Mutex<Option<HardwareTelemetry>>,
) -> Option<HardwareTelemetry> {
    if wd.shutdown_requested || wd.last_sample_at.is_none() {
        return None;
    }
    cache
        .lock()
        .ok()?
        .as_ref()
        .filter(|sample| sample.generation == wd.generation)
        .cloned()
}

fn accept_hwmon_observed_sample(
    wd: &mut HwmonWatchdogState,
    received: Instant,
    age_ms: u64,
) -> bool {
    let first = accept_hwmon_sample(wd, received);
    wd.last_sample_at = received
        .checked_sub(Duration::from_millis(age_ms))
        .or(Some(received));
    first
}

fn accept_hwmon_sample(wd: &mut HwmonWatchdogState, now: Instant) -> bool {
    let first = wd.ready_since.is_none();
    let ready_since = *wd.ready_since.get_or_insert(now);
    wd.last_sample_at = Some(now);
    wd.status = HwmonStatus::Ready;
    wd.malformed_sample = false;
    wd.last_error = None;
    if now.saturating_duration_since(ready_since) >= HWMON_STABLE_RUN {
        wd.restart_count = 0;
    }
    first
}

fn accepts_hwmon_generation(wd: &HwmonWatchdogState, generation: u64) -> bool {
    !wd.shutdown_requested && wd.generation == generation
}

#[test]
fn hardware_package_provenance_and_watchdog_restart_are_independent() {
    let mut cpu = CpuTelemetry {
        package_temp_c: Some(52.0),
        max_core_temp_c: Some(65.0),
        package_temp_sensor: Some("Core #1".into()),
        ..Default::default()
    };
    validate_cpu_package(&mut cpu);
    assert_eq!(cpu.package_temp_c, None);
    assert_eq!(cpu.max_core_temp_c, Some(65.0));
    cpu.package_temp_sensor = Some("CPU Package".into());
    cpu.package_temp_c = Some(55.0);
    validate_cpu_package(&mut cpu);
    assert_eq!(cpu.package_temp_c, Some(55.0));

    let mut wd = HwmonWatchdogState {
        generation: 2,
        ..Default::default()
    };
    assert!(!accepts_hwmon_generation(&wd, 1));
    assert!(accepts_hwmon_generation(&wd, 2));
    wd.shutdown_requested = true;
    assert!(!accepts_hwmon_generation(&wd, 2));
    assert_eq!(
        hwmon_diagnostics::managed_diagnostic("driver telemetry initialized"),
        None
    );
}

fn start_hwmon_watchdog(
    telemetry_cache: Arc<Mutex<Option<HardwareTelemetry>>>,
    child_holder: Arc<Mutex<Option<Child>>>,
    watchdog_state: Arc<Mutex<HwmonWatchdogState>>,
) {
    std::thread::Builder::new()
        .name("nexus-hwmon-watchdog".to_string())
        .spawn(move || {
            loop {
                std::thread::sleep(Duration::from_secs(1));

                let now = Instant::now();

                let (action, generation) = {
                    let Ok(_lifecycle) = HWMON_LIFECYCLE.lock() else {
                        return;
                    };
                    let Ok(mut wd) = watchdog_state.lock() else {
                        return;
                    };
                    let (child_alive, exit_status) = check_sidecar_child_live(&child_holder, true);
                    let action =
                        evaluate_hwmon_watchdog_step(&mut wd, child_alive, exit_status, now);
                    let stopped_child = match action {
                        HwmonWatchdogAction::RestartAfterBackoff {
                            kill_hung_child, ..
                        }
                        | HwmonWatchdogAction::StopWithFailure {
                            kill_hung_child, ..
                        } => {
                            if let Some(failure) = wd.last_failure {
                                hwmon_diagnostics::record(
                                    failure.stage,
                                    wd.status.log_name(),
                                    wd.generation,
                                    wd.restart_count,
                                    failure.code,
                                );
                            }
                            advance_hwmon_generation(&mut wd);
                            if kill_hung_child {
                                child_holder.lock().ok().and_then(|mut guard| guard.take())
                            } else {
                                None
                            }
                        }
                        _ => None,
                    };
                    let generation = wd.generation;
                    drop(wd);
                    let stopped =
                        stop_hwmon_child(&child_holder, stopped_child, &watchdog_state, generation);
                    let action = if stopped.is_err() {
                        HwmonWatchdogAction::Idle
                    } else {
                        action
                    };
                    (action, generation)
                };

                match action {
                    HwmonWatchdogAction::ExitThread => break,
                    HwmonWatchdogAction::Idle => continue,
                    HwmonWatchdogAction::StopWithFailure {
                        kill_hung_child: _,
                        driver_blocked: _,
                    } => {
                        continue;
                    }
                    HwmonWatchdogAction::RestartAfterBackoff {
                        delay_secs,
                        kill_hung_child: _,
                    } => {
                        let mut cancelled_or_shutdown = false;
                        for _ in 0..(delay_secs * 5) {
                            std::thread::sleep(Duration::from_millis(200));
                            if let Ok(wd) = watchdog_state.lock() {
                                if wd.shutdown_requested {
                                    return;
                                }
                                if !accepts_hwmon_generation(&wd, generation) {
                                    cancelled_or_shutdown = true;
                                    break;
                                }
                            }
                        }

                        if cancelled_or_shutdown {
                            continue;
                        }
                        if watchdog_state
                            .lock()
                            .map(|wd| !accepts_hwmon_generation(&wd, generation))
                            .unwrap_or(false)
                        {
                            continue;
                        }

                        let _ = spawn_hwmon_sidecar(
                            Arc::clone(&telemetry_cache),
                            Arc::clone(&child_holder),
                            Arc::clone(&watchdog_state),
                            generation,
                        );
                    }
                }
            }
        })
        .ok();
}

#[tauri::command]
fn get_hwmon_status(state: State<'_, AppState>) -> HwmonStatusResponse {
    let now = Instant::now();
    if let Ok(wd) = state.hwmon_watchdog.lock() {
        let (has_live_child, _) = check_sidecar_child_live(&state.hw_sidecar_child, false);
        let (telemetry_stale, sample_age_ms) = compute_hwmon_staleness(&wd, has_live_child, now);
        HwmonStatusResponse {
            generation: wd.generation,
            status: wd.status,
            restart_count: wd.restart_count,
            last_error: wd.last_error.clone(),
            telemetry_stale,
            sample_age_ms,
        }
    } else {
        HwmonStatusResponse {
            generation: 0,
            status: HwmonStatus::Offline,
            restart_count: 0,
            last_error: Some("Не удалось прочитать статус Watchdog".to_string()),
            telemetry_stale: false,
            sample_age_ms: None,
        }
    }
}

fn begin_hwmon_manual_restart(wd: &mut HwmonWatchdogState) -> Option<u64> {
    if wd.shutdown_requested || wd.manual_restart_in_progress {
        return None;
    }
    advance_hwmon_generation(wd);
    wd.manual_restart_in_progress = true;
    wd.status = HwmonStatus::Restarting;
    wd.restart_count = 0;
    wd.auto_restarts_exhausted = false;
    wd.last_error = None;
    wd.spawn_failure = None;
    wd.last_failure = None;
    wd.last_sample_at = None;
    wd.ready_since = None;
    Some(wd.generation)
}

#[tauri::command]
async fn restart_hwmon(state: State<'_, AppState>) -> Result<(), String> {
    let telemetry_cache = Arc::clone(&state.hw_telemetry);
    let child_holder = Arc::clone(&state.hw_sidecar_child);
    let watchdog_state = Arc::clone(&state.hwmon_watchdog);

    tauri::async_runtime::spawn_blocking(move || {
        let generation = {
            let mut wd = watchdog_state
                .lock()
                .map_err(|_| "Недоступно состояние службы датчиков")?;
            let generation = begin_hwmon_manual_restart(&mut wd)
                .ok_or("Перезапуск службы датчиков сейчас недоступен")?;
            hwmon_diagnostics::record(
                "manual_restart",
                wd.status.log_name(),
                generation,
                wd.restart_count,
                None,
            );
            if let Ok(mut cache) = telemetry_cache.lock() {
                *cache = None;
            }
            generation
        };

        let res = spawn_hwmon_sidecar(
            Arc::clone(&telemetry_cache),
            Arc::clone(&child_holder),
            Arc::clone(&watchdog_state),
            generation,
        );

        if let Ok(mut wd) = watchdog_state.lock() {
            wd.manual_restart_in_progress = false;
        }

        res
    })
    .await
    .map_err(|e| format!("Ошибка потока перезапуска сайдкара: {e}"))?
}

fn build_storage_temp_items(lhm_items: &[StorageTempItem]) -> Vec<StorageTempItem> {
    static FALLBACK_CACHE: std::sync::OnceLock<Mutex<Option<(Instant, Vec<StorageTempItem>)>>> =
        std::sync::OnceLock::new();

    if lhm_items.is_empty() {
        let cache_mutex = FALLBACK_CACHE.get_or_init(|| Mutex::new(None));
        if let Ok(guard) = cache_mutex.lock() {
            if let Some((at, ref cached)) = *guard {
                if at.elapsed() < Duration::from_secs(5) {
                    return cached.clone();
                }
            }
        }
    }

    let smart_disks = storage_smart::query_physical_disks_smart_cached(false);
    let disks = Disks::new_with_refreshed_list();

    let mut total_vol_bytes: f64 = 0.0;
    let mut used_vol_bytes: f64 = 0.0;
    let mut volume_rows: Vec<StorageTempItem> = Vec::new();
    for d in disks.iter() {
        let total = d.total_space() as f64;
        if total <= 0.0 {
            continue;
        }
        let used = (total - (d.available_space() as f64)).max(0.0);
        total_vol_bytes += total;
        used_vol_bytes += used;
        let used_pct = Some(((used / total) * 100.0) as f32);
        let mount = d.mount_point().to_string_lossy().to_string();
        let disk_name = d.name().to_string_lossy().to_string();
        volume_rows.push(StorageTempItem {
            name: if disk_name.is_empty() {
                format!("Том ({mount})")
            } else {
                format!("{disk_name} ({mount})")
            },
            used_percent: used_pct,
            ..Default::default()
        });
    }
    let overall_used_pct = if total_vol_bytes > 0.0 {
        Some(((used_vol_bytes / total_vol_bytes) * 100.0) as f32)
    } else {
        None
    };

    if !lhm_items.is_empty() {
        return merge_lhm_storage_items(lhm_items, &smart_disks, overall_used_pct);
    }

    let result = if !smart_disks.is_empty() {
        let single_drive = smart_disks.len() == 1;
        let mut items: Vec<StorageTempItem> = smart_disks
            .iter()
            .map(|s| StorageTempItem {
                name: format!("{} ({})", s.model, s.kind),
                temp_c: s.temp_c.map(|t| t as f32),
                used_percent: if single_drive { overall_used_pct } else { None },
                device_id: s.device_id,
                temperature_kind: Some(storage_temperature_kind(s).to_owned()),
                temperature_source: s.temp_c.map(|_| "Windows SMART".to_owned()),
                temperature_channels: s.temperature_channels.clone(),
                ..Default::default()
            })
            .collect();
        if !single_drive {
            items.extend(volume_rows);
        }
        items
    } else {
        volume_rows
    };

    let cache_mutex = FALLBACK_CACHE.get_or_init(|| Mutex::new(None));
    if let Ok(mut guard) = cache_mutex.lock() {
        *guard = Some((Instant::now(), result.clone()));
    }
    result
}

fn storage_temperature_kind(disk: &storage_smart::SmartDiskMetrics) -> &'static str {
    if disk.kind.starts_with("NVMe") {
        "nvme_composite"
    } else {
        "smart_current"
    }
}

pub(crate) fn merge_lhm_storage_items(
    lhm_items: &[StorageTempItem],
    smart_disks: &[storage_smart::SmartDiskMetrics],
    overall_used_pct: Option<f32>,
) -> Vec<StorageTempItem> {
    lhm_items
        .iter()
        .map(|item| {
            let mut merged = item.clone();
            // Old sidecars did not label the source channel.
            if !matches!(
                item.temperature_kind.as_deref(),
                Some("nvme_composite" | "smart_current")
            ) {
                merged.temp_c = None;
                merged.temperature_source = None;
            }
            let model = item.name.split_whitespace().collect::<Vec<_>>().join(" ");
            let mut matches = smart_disks.iter().filter(|disk| {
                !model.is_empty()
                    && model.eq_ignore_ascii_case(
                        &disk.model.split_whitespace().collect::<Vec<_>>().join(" "),
                    )
                    && item.device_id.is_none_or(|id| disk.device_id == Some(id))
            });
            if let (Some(disk), None) = (matches.next(), matches.next()) {
                if merged.temp_c.is_none()
                    && let Some(temp) = disk.temp_c
                {
                    merged.temp_c = Some(temp as f32);
                    merged.temperature_kind = Some(storage_temperature_kind(disk).into());
                    merged.temperature_source = Some("Windows SMART".into());
                }
                for channel in &disk.temperature_channels {
                    if !merged
                        .temperature_channels
                        .iter()
                        .any(|old| old.index == channel.index && old.kind == channel.kind)
                    {
                        merged.temperature_channels.push(channel.clone());
                    }
                }
            }
            if merged.used_percent.is_none() && smart_disks.len() <= 1 && lhm_items.len() == 1 {
                merged.used_percent = overall_used_pct;
            }
            merged
        })
        .collect()
}

fn cpu_load_reading(cpu_count: usize, usage: f32) -> Option<f32> {
    (cpu_count > 0 && (0.0..=100.0).contains(&usage)).then_some(usage)
}

#[tauri::command]
async fn get_hardware_telemetry(state: State<'_, AppState>) -> Result<HardwareTelemetry, String> {
    let sys_arc = Arc::clone(&state.sys);
    let hw_telemetry_arc = Arc::clone(&state.hw_telemetry);
    let hw_sidecar_child_arc = Arc::clone(&state.hw_sidecar_child);
    let hwmon_watchdog_arc = Arc::clone(&state.hwmon_watchdog);
    let gpu_pdh_arc = Arc::clone(&state.gpu_pdh);

    tauri::async_runtime::spawn_blocking(move || {
        // Читаем базовые данные и поточную загрузку процессора из sysinfo
        let (
            fallback_cpu_name,
            base_clock_mhz,
            usage_percent,
            physical_cores,
            logical_cores,
            core_loads,
        ) = if let Ok(mut sys) = sys_arc.lock() {
            sys.refresh_cpu_frequency();
            let cpus = sys.cpus();
            let name = cpus
                .first()
                .map(|c| c.brand().trim().to_string())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "Процессор x64".to_string());
            let (sum, count) = cpus
                .iter()
                .map(|cpu| cpu.frequency())
                .filter(|&mhz| mhz > 0)
                .fold((0_u64, 0_u64), |(sum, count), mhz| (sum + mhz, count + 1));
            let avg_freq = (count > 0).then(|| sum as f32 / count as f32);
            let cpu_usage = sys.global_cpu_usage();
            let loads: Vec<f32> = cpus.iter().map(|c| c.cpu_usage()).collect();
            let phys = sys.physical_core_count().unwrap_or(cpus.len()) as u32;
            (
                name,
                avg_freq,
                cpu_load_reading(cpus.len(), cpu_usage),
                phys,
                cpus.len() as u32,
                loads,
            )
        } else {
            ("Процессор x64".to_string(), None, None, 0, 0, Vec::new())
        };

        let hvci_enabled = gpu_fallback::is_hvci_enabled();
        let (generation, has_live_child, watchdog_stale, watchdog_age_ms, existing_telemetry) =
            hwmon_watchdog_arc
                .lock()
                .map(|wd| {
                    let (live, _) = check_sidecar_child_live(&hw_sidecar_child_arc, false);
                    let (stale, age) = compute_hwmon_staleness(&wd, live, Instant::now());
                    (
                        wd.generation,
                        live,
                        stale,
                        age,
                        hwmon_current_generation(&wd, &hw_telemetry_arc),
                    )
                })
                .unwrap_or((0, false, true, None, None));

        if let Some(mut data) = existing_telemetry {
            let needs_gpu_pdh =
                data.gpus.is_empty() || data.gpus.iter().any(|gpu| gpu.load_percent.is_none());
            let (pdh_gpu_load, pdh_cpu_clock) = gpu_pdh_arc
                .lock()
                .ok()
                .map(|mut s| s.sample_hardware_pdh(needs_gpu_pdh, base_clock_mhz))
                .unwrap_or((None, None));

            data.telemetry_stale = watchdog_stale;
            data.sample_age_ms = watchdog_age_ms;
            data.sidecar_online = has_live_child && !watchdog_stale;

            if data.cpu.name.is_empty() || data.cpu.name == "Процессор" {
                data.cpu.name = fallback_cpu_name;
            }
            data.cpu.usage_percent = usage_percent;
            data.cpu.base_clock_mhz = base_clock_mhz;
            data.cpu.physical_cores = physical_cores;
            data.cpu.logical_cores = logical_cores;
            data.cpu.core_loads = core_loads;
            data.cpu.hvci_enabled = hvci_enabled;
            if data.cpu.avg_clock_mhz.is_none() {
                data.cpu.avg_clock_mhz = pdh_cpu_clock;
            }

            gpu_fallback::enrich_gpus(&mut data.gpus, pdh_gpu_load);
            data.storage_temps = build_storage_temp_items(&data.storage_temps);

            if let Ok(wd) = hwmon_watchdog_arc.lock()
                && accepts_hwmon_generation(&wd, generation)
            {
                data.telemetry_stale |= wd.stream_closed
                    || aurora_core::contracts::now().saturating_sub(data.timestamp_ms)
                        >= HWMON_STALE_THRESHOLD.as_millis() as u64;
                data.sidecar_online &= !data.telemetry_stale;
                if data.sidecar_online {
                    settings::consider_hardware(
                        data.cpu.package_temp_c,
                        data.gpus
                            .iter()
                            .filter_map(|gpu| gpu.core_temp_c)
                            .reduce(f32::max),
                    );
                }
                return Ok(data);
            }
            return Err("Поколение службы датчиков сменилось во время опроса".into());
        }

        // Если sidecar еще инициализируется, возвращаем доступные метрики ОС + DXGI + PDH + NVMe IOCTL
        let mut fallback_gpus = Vec::new();
        let (pdh_gpu_load, pdh_cpu_clock) = gpu_pdh_arc
            .lock()
            .ok()
            .map(|mut s| s.sample_hardware_pdh(true, base_clock_mhz))
            .unwrap_or((None, None));
        gpu_fallback::enrich_gpus(&mut fallback_gpus, pdh_gpu_load);

        let storage_temps = build_storage_temp_items(&[]);

        Ok(HardwareTelemetry {
            sidecar_version: None,
            libre_version: None,
            is_admin: check_is_elevated_admin(),
            sidecar_online: false,
            timestamp_ms: 0,
            generation,
            protocol_version: 0,
            sample_sequence: 0,
            partial: false,
            telemetry_stale: watchdog_stale,
            sample_age_ms: watchdog_age_ms,
            cpu: CpuTelemetry {
                name: fallback_cpu_name,
                package_temp_c: None,
                package_temp_sensor: None,
                package_temp_unavailable: None,
                max_core_temp_c: None,
                avg_clock_mhz: pdh_cpu_clock,
                power_watts: None,
                voltage_v: None,
                core_temps: Vec::new(),
                usage_percent,
                base_clock_mhz,
                physical_cores,
                logical_cores,
                core_loads,
                hvci_enabled,
            },
            gpus: fallback_gpus,
            motherboard_name: "Ожидание инициализации датчиков LibreHardwareMonitor...".to_string(),
            motherboard_temps: Vec::new(),
            system_fans: Vec::new(),
            storage_temps,
        })
    })
    .await
    .map_err(|e| format!("Ошибка потока аппаратной телеметрии: {e}"))?
}

// Раскрытие переменных окружения Windows (%APPDATA%, %LOCALAPPDATA%, %ProgramFiles% и остальных).
fn expand_environment_path(input: &str) -> String {
    #[cfg(target_os = "windows")]
    {
        use std::ffi::OsString;
        use std::os::windows::ffi::{OsStrExt, OsStringExt};

        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn ExpandEnvironmentStringsW(src: *const u16, dst: *mut u16, size: u32) -> u32;
        }

        let wide: Vec<u16> = std::ffi::OsStr::new(input)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        unsafe {
            let needed = ExpandEnvironmentStringsW(wide.as_ptr(), std::ptr::null_mut(), 0);
            if needed > 1 {
                let mut buf = vec![0u16; needed as usize];
                let written = ExpandEnvironmentStringsW(wide.as_ptr(), buf.as_mut_ptr(), needed);
                if written > 0 {
                    let end = buf.iter().position(|unit| *unit == 0).unwrap_or(buf.len());
                    return OsString::from_wide(&buf[..end])
                        .to_string_lossy()
                        .into_owned();
                }
            }
        }
    }
    expand_env_vars(input)
}

fn cut_executable_path(input: &str) -> String {
    let lower = input.to_ascii_lowercase();
    let end = [".exe", ".lnk", ".bat", ".cmd", ".com", ".msc"]
        .into_iter()
        .flat_map(|extension| {
            lower
                .match_indices(extension)
                .map(move |(start, _)| start + extension.len())
        })
        .filter(|&end| {
            input[end..]
                .chars()
                .next()
                .is_none_or(|next| matches!(next, ' ' | '\t' | '"' | ','))
        })
        .min()
        .unwrap_or(input.len());
    input[..end].trim().trim_matches('"').to_string()
}

/// Раскрывает переменные, снимает кавычки и отрезает аргументы после исполняемого файла.
fn sanitize_launch_path(raw: &str) -> String {
    let expanded = expand_environment_path(raw.trim());
    let trimmed = expanded.trim();
    if let Some((path, _)) = trimmed
        .strip_prefix('"')
        .and_then(|rest| rest.split_once('"'))
    {
        return path.trim().to_owned();
    }
    cut_executable_path(trimmed)
}

// Раскрытие переменных окружения Windows вида %VAR%
fn expand_env_vars(input: &str) -> String {
    let mut result = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();

    while let Some(ch) = chars.next() {
        if ch == '%' {
            let mut var_name = String::new();
            let mut found_closing = false;
            for next_ch in chars.by_ref() {
                if next_ch == '%' {
                    found_closing = true;
                    break;
                }
                var_name.push(next_ch);
            }
            if found_closing && !var_name.is_empty() {
                if let Ok(val) = std::env::var(&var_name) {
                    result.push_str(&val);
                } else {
                    result.push('%');
                    result.push_str(&var_name);
                    result.push('%');
                }
            } else {
                result.push('%');
                result.push_str(&var_name);
            }
        } else {
            result.push(ch);
        }
    }
    result
}

// Извлечение чистого пути к исполняемому файлу из строки команды реестра
fn extract_clean_path(raw_command: &str) -> String {
    let candidate = sanitize_launch_path(raw_command);
    if candidate.is_empty() {
        return String::new();
    }

    if !candidate.is_empty() && !candidate.contains('\\') && !candidate.contains('/') {
        if let Ok(windir) = std::env::var("WINDIR") {
            let sys32 = Path::new(&windir).join("System32").join(&candidate);
            if sys32.exists() {
                return sys32.to_string_lossy().to_string();
            }
            let win_root = Path::new(&windir).join(&candidate);
            if win_root.exists() {
                return win_root.to_string_lossy().to_string();
            }
        }
    }

    candidate
}

#[cfg(target_os = "windows")]
fn startup_approved_disabled(root: winreg::HKEY, subkey: &str, name: &str) -> bool {
    let Ok(key) = RegKey::predef(root).open_subkey_with_flags(subkey, KEY_READ) else {
        return false;
    };
    let Ok(raw) = key.get_raw_value(name) else {
        return false;
    };
    match raw.bytes.first().copied() {
        None | Some(0x02) => false,
        Some(0x03) => true,
        Some(byte) => byte % 2 == 1,
    }
}

#[cfg(windows)]
fn restore_startup_approved_if_disabled(
    root: winreg::HKEY,
    subkey: &str,
    name: &str,
    transaction: Option<&winreg::transaction::Transaction>,
) -> Result<(), String> {
    use std::io::ErrorKind;
    let hive = RegKey::predef(root);
    let open = |access| match transaction {
        Some(transaction) => hive.open_subkey_transacted_with_flags(subkey, transaction, access),
        None => hive.open_subkey_with_flags(subkey, access),
    };
    let approval = |key: &RegKey| match key.get_raw_value(name) {
        Ok(raw) if raw.vtype != RegType::REG_BINARY || raw.bytes.is_empty() => {
            Err(std::io::Error::new(
                ErrorKind::InvalidData,
                "Недостоверный формат StartupApproved",
            ))
        }
        Ok(raw) => Ok(Some(raw)),
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err),
    };
    let describe =
        |err: std::io::Error| format!("Не удалось проверить или обновить StartupApproved: {err}");
    let read = KEY_READ | KEY_WOW64_64KEY;
    let key = match open(read) {
        Ok(key) => key,
        Err(err) if err.kind() == ErrorKind::NotFound => return Ok(()),
        Err(err) => return Err(describe(err)),
    };
    if approval(&key)
        .map_err(describe)?
        .is_none_or(|raw| raw.bytes[0] % 2 == 0)
    {
        return Ok(());
    }
    drop(key);
    let key = open(read | KEY_SET_VALUE).map_err(describe)?;
    if let Some(mut raw) = approval(&key).map_err(describe)?
        && raw.bytes[0] % 2 == 1
    {
        raw.bytes.resize(raw.bytes.len().max(12), 0);
        raw.bytes[0] = 0x02;
        raw.bytes[4..].fill(0);
        key.set_raw_value(name, &raw).map_err(describe)?;
    }
    Ok(())
}

fn read_registry_run_items(
    root: winreg::HKEY,
    subkey_path: &str,
    access: u32,
    source_tag: &str,
    location_label: &str,
    enabled: bool,
    seen_ids: &mut HashSet<String>,
    items: &mut Vec<StartupItem>,
) {
    let hive = RegKey::predef(root);
    let Ok(key) = hive.open_subkey_with_flags(subkey_path, access) else {
        return;
    };

    for value_res in key.enum_values() {
        let Ok((name, _raw_val)) = value_res else {
            continue;
        };
        if name.trim().is_empty() {
            continue;
        }
        let Ok(command) = key.get_value::<String, _>(&name) else {
            continue;
        };

        let id = format!("reg|{}|{}", source_tag, name.to_lowercase());
        if !seen_ids.insert(id.clone()) {
            continue;
        }

        let clean_path = extract_clean_path(&command);
        let file_exists = startup_target_exists(&clean_path);
        let approved_off = enabled
            && match source_tag {
                "HKCU_RUN" => startup_approved_disabled(
                    HKEY_CURRENT_USER,
                    r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run",
                    &name,
                ),
                "HKLM_RUN" => startup_approved_disabled(
                    HKEY_LOCAL_MACHINE,
                    r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run",
                    &name,
                ),
                "HKLM_WOW64_RUN" => startup_approved_disabled(
                    HKEY_LOCAL_MACHINE,
                    r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run32",
                    &name,
                ),
                _ => false,
            };

        items.push(StartupItem {
            id,
            name,
            command,
            clean_path,
            location: location_label.to_string(),
            enabled: enabled && !approved_off,
            file_exists,
            phantom: false,
        });
    }
}

const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;

fn is_reparse_meta(meta: &std::fs::Metadata) -> bool {
    if meta.file_type().is_symlink() {
        return true;
    }
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::fs::MetadataExt;
        return (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0;
    }
    #[cfg(not(target_os = "windows"))]
    {
        false
    }
}

fn allowed_startup_folders() -> Vec<PathBuf> {
    #[cfg(windows)]
    {
        use windows::Win32::UI::Shell::{FOLDERID_CommonStartup, FOLDERID_Startup};
        [FOLDERID_Startup, FOLDERID_CommonStartup]
            .iter()
            .filter_map(windows_host::known_folder)
            .collect()
    }
    #[cfg(not(windows))]
    Vec::new()
}

fn validate_startup_folder_item_paths(
    raw_base_path: &str,
    allowed_dirs: &[PathBuf],
) -> Result<(PathBuf, PathBuf, String), String> {
    let trimmed = raw_base_path.trim();
    if trimmed.is_empty() || trimmed.contains('\0') {
        return Err("Некорректный пустой путь элемента автозагрузки".to_string());
    }
    if trimmed.ends_with('\\') || trimmed.ends_with('/') {
        return Err("Путь автозагрузки не должен указывать на каталог".to_string());
    }

    let raw_path = Path::new(trimmed);
    for comp in raw_path.components() {
        if matches!(
            comp,
            std::path::Component::ParentDir | std::path::Component::CurDir
        ) {
            return Err("Запрещён обход каталогов (.. / .) в пути автозагрузки".to_string());
        }
    }

    let Some(parent) = raw_path.parent() else {
        return Err("Не удалось определить родительский каталог автозагрузки".to_string());
    };
    let Some(file_name_os) = raw_path.file_name() else {
        return Err("Не удалось определить имя файла автозагрузки".to_string());
    };
    let file_name = file_name_os.to_string_lossy().to_string();
    if file_name.is_empty()
        || file_name.contains('\\')
        || file_name.contains('/')
        || file_name.eq_ignore_ascii_case("desktop.ini")
    {
        return Err(format!("Недопустимое имя файла автозагрузки: {file_name}"));
    }
    if file_name.to_ascii_lowercase().ends_with(".disabled") {
        return Err(
            "Передайте базовый путь элемента автозагрузки без суффикса .disabled".to_string(),
        );
    }

    let parent_meta = std::fs::symlink_metadata(parent)
        .map_err(|e| format!("Разрешённая папка автозагрузки недоступна: {e}"))?;
    if !parent_meta.is_dir() || is_reparse_meta(&parent_meta) {
        return Err(
            "Каталог автозагрузки не является обычной директорией или является reparse point"
                .to_string(),
        );
    }
    let canon_parent = std::fs::canonicalize(parent)
        .map_err(|e| format!("Не удалось канонизировать каталог автозагрузки: {e}"))?;

    let mut allowed_match = false;
    for allowed in allowed_dirs {
        let Ok(allowed_meta) = std::fs::symlink_metadata(allowed) else {
            continue;
        };
        if !allowed_meta.is_dir() || is_reparse_meta(&allowed_meta) {
            continue;
        }
        if let Ok(canon_allowed) = std::fs::canonicalize(allowed) {
            if canon_allowed == canon_parent {
                allowed_match = true;
                break;
            }
        }
    }
    if !allowed_match {
        return Err(
            "Путь находится за пределами разрешённых папок автозагрузки Windows".to_string(),
        );
    }

    let candidate_base = canon_parent.join(&file_name);
    let candidate_disabled = canon_parent.join(format!("{file_name}.disabled"));

    let mut any_exists = false;
    for candidate in [&candidate_base, &candidate_disabled] {
        match std::fs::symlink_metadata(candidate) {
            Ok(meta) => {
                any_exists = true;
                if meta.is_dir() {
                    return Err("Операции с подкаталогами в автозагрузке запрещены".to_string());
                }
                if is_reparse_meta(&meta) {
                    return Err(
                        "Симлинки, junction и reparse points в папке автозагрузки запрещены"
                            .to_string(),
                    );
                }
                let canon_file = std::fs::canonicalize(candidate).map_err(|e| {
                    format!("Не удалось проверить канонический путь файла автозагрузки: {e}")
                })?;
                if canon_file.parent() != Some(canon_parent.as_path()) {
                    return Err(
                        "Объект автозагрузки указывает за пределы разрешённой папки".to_string()
                    );
                }
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => {
                return Err(format!("Ошибка проверки файла автозагрузки: {err}"));
            }
        }
    }
    if !any_exists {
        return Err("Элемент автозагрузки не найден в разрешённой папке".to_string());
    }

    Ok((candidate_base, candidate_disabled, file_name))
}

fn scan_startup_folder(
    dir_path: &Path,
    location_label: &str,
    approved_root: Option<winreg::HKEY>,
    items: &mut Vec<StartupItem>,
    seen_ids: &mut HashSet<String>,
) {
    let Ok(dir_meta) = std::fs::symlink_metadata(dir_path) else {
        return;
    };
    if !dir_meta.is_dir() || is_reparse_meta(&dir_meta) {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir_path) else {
        return;
    };

    for entry_res in entries {
        let Ok(entry) = entry_res else {
            continue;
        };
        let path = entry.path();
        let Ok(meta) = std::fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.is_dir() || is_reparse_meta(&meta) {
            continue;
        }

        let Some(file_name_os) = path.file_name() else {
            continue;
        };
        let file_name = file_name_os.to_string_lossy().to_string();

        if file_name.eq_ignore_ascii_case("desktop.ini") {
            continue;
        }

        let is_disabled = file_name.to_lowercase().ends_with(".disabled");
        let enabled = !is_disabled;

        let base_path_str = if is_disabled {
            let full = path.to_string_lossy().to_string();
            full[..full.len() - ".disabled".len()].to_string()
        } else {
            path.to_string_lossy().to_string()
        };

        let id = format!("dir|{}", base_path_str);
        if !seen_ids.insert(id.clone()) {
            continue;
        }

        let display_name = Path::new(&base_path_str)
            .file_stem()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| file_name.clone());

        let actual_path_str = path.to_string_lossy().to_string();
        let resolved_target = if startup::is_shortcut(&path) {
            shortcut_target(Path::new(&actual_path_str))
        } else {
            None
        };
        let clean_path = resolved_target
            .clone()
            .unwrap_or_else(|| actual_path_str.clone());
        let file_exists = if startup::is_shortcut(&path) {
            resolved_target
                .as_ref()
                .is_some_and(|target| Path::new(target).exists())
        } else {
            path.exists()
        };
        let approved_off = enabled
            && approved_root
                .map(|root| {
                    startup_approved_disabled(
                        root,
                        r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\StartupFolder",
                        &file_name,
                    )
                })
                .unwrap_or(false);

        items.push(StartupItem {
            id,
            name: display_name,
            command: actual_path_str.clone(),
            clean_path,
            location: location_label.to_string(),
            enabled: enabled && !approved_off,
            file_exists,
            phantom: false,
        });
    }
}

#[derive(Default)]
struct StartupSnapshot {
    items: HashMap<String, StartupItem>,
    observed_at: Option<u64>,
}

static STARTUP_SNAPSHOT: std::sync::LazyLock<Mutex<StartupSnapshot>> =
    std::sync::LazyLock::new(|| Mutex::new(StartupSnapshot::default()));

#[tauri::command]
async fn get_startup_items() -> Result<Vec<StartupItem>, String> {
    tauri::async_runtime::spawn_blocking(|| {
        let mut snapshot = STARTUP_SNAPSHOT
            .lock()
            .map_err(|_| "Список автозагрузки недоступен")?;
        let items = collect_startup_items();
        snapshot.items = items
            .iter()
            .map(|item| (item.id.clone(), item.clone()))
            .collect();
        snapshot.observed_at = Some(aurora_core::contracts::now());
        Ok(items)
    })
    .await
    .map_err(|e| format!("Ошибка потока чтения автозагрузки: {e}"))?
}

fn verified_startup_item(
    snapshot: &HashMap<String, StartupItem>,
    current: &[StartupItem],
    id: &str,
) -> Result<StartupItem, String> {
    let old = snapshot
        .get(id)
        .ok_or("Запись отсутствует в показанном списке автозагрузки")?;
    let fresh = current
        .iter()
        .find(|item| {
            item.id == id
                && item.command == old.command
                && item.location == old.location
                && item.clean_path == old.clean_path
                && item.enabled == old.enabled
                && item.phantom == old.phantom
        })
        .ok_or("Запись автозагрузки изменилась. Обновите список перед действием")?;
    Ok(fresh.clone())
}

fn collect_startup_items() -> Vec<StartupItem> {
    let mut items = Vec::new();
    let mut seen_ids = HashSet::new();

    #[cfg(target_os = "windows")]
    {
        read_registry_run_items(
            HKEY_CURRENT_USER,
            RUN_KEY_PATH,
            KEY_READ,
            "HKCU_RUN",
            "HKCU (Реестр)",
            true,
            &mut seen_ids,
            &mut items,
        );
        read_registry_run_items(
            HKEY_LOCAL_MACHINE,
            RUN_KEY_PATH,
            KEY_READ | KEY_WOW64_64KEY,
            "HKLM_RUN",
            "HKLM (Система)",
            true,
            &mut seen_ids,
            &mut items,
        );
        read_registry_run_items(
            HKEY_LOCAL_MACHINE,
            RUN_WOW64_KEY_PATH,
            KEY_READ | KEY_WOW64_64KEY,
            "HKLM_WOW64_RUN",
            "HKLM (Система)",
            true,
            &mut seen_ids,
            &mut items,
        );

        let disabled_sources = [
            ("HKCU_RUN", "HKCU (Реестр)"),
            ("HKLM_RUN", "HKLM (Система)"),
            ("HKLM_WOW64_RUN", "HKLM (Система)"),
        ];
        for (source_tag, location_label) in disabled_sources {
            let subkey = format!(r"{}\{}", NEXUS_DISABLED_REG_BASE, source_tag);
            let hive = if source_tag == "HKCU_RUN" {
                HKEY_CURRENT_USER
            } else {
                HKEY_LOCAL_MACHINE
            };
            read_registry_run_items(
                hive,
                &subkey,
                KEY_READ,
                source_tag,
                location_label,
                false,
                &mut seen_ids,
                &mut items,
            );
        }

        read_registry_run_items(
            HKEY_CURRENT_USER,
            NEXUS_DISABLED_REG_BASE,
            KEY_READ,
            "HKCU_RUN",
            "HKCU (Реестр)",
            false,
            &mut seen_ids,
            &mut items,
        );
    }

    #[cfg(windows)]
    for (folder, label, hive) in [
        (
            windows::Win32::UI::Shell::FOLDERID_Startup,
            "Папка Автозагрузка",
            HKEY_CURRENT_USER,
        ),
        (
            windows::Win32::UI::Shell::FOLDERID_CommonStartup,
            "Общая автозагрузка",
            HKEY_LOCAL_MACHINE,
        ),
    ] {
        if let Some(directory) = windows_host::known_folder(&folder) {
            scan_startup_folder(&directory, label, Some(hive), &mut items, &mut seen_ids);
        }
    }

    #[cfg(target_os = "windows")]
    {
        append_msix_startup(&mut items, &mut seen_ids);
        append_orphan_approved(&mut items, &mut seen_ids);
    }

    items.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    items
}

fn pretty_store_name(family: &str) -> String {
    let base = family.split('_').next().unwrap_or(family);
    let short = base.rsplit('.').next().unwrap_or(base);
    short.replace('-', " ")
}

#[allow(dead_code)]
fn name_already_listed(items: &[StartupItem], name: &str) -> bool {
    items
        .iter()
        .any(|item| item.name.eq_ignore_ascii_case(name))
}

#[cfg(target_os = "windows")]
fn append_msix_startup(items: &mut Vec<StartupItem>, seen_ids: &mut HashSet<String>) {
    let base = r"Software\Classes\Local Settings\Software\Microsoft\Windows\CurrentVersion\AppModel\SystemAppData";
    let Ok(root) = RegKey::predef(HKEY_CURRENT_USER).open_subkey(base) else {
        return;
    };
    for family in root.enum_keys().filter_map(|item| item.ok()) {
        let tasks_path = format!(r"{}\{}\StartupTasks", base, family);
        let Ok(tasks) = RegKey::predef(HKEY_CURRENT_USER).open_subkey(&tasks_path) else {
            continue;
        };
        for task in tasks.enum_keys().filter_map(|item| item.ok()) {
            let Ok(task_key) = tasks.open_subkey(&task) else {
                continue;
            };
            let state: u32 = task_key.get_value("State").unwrap_or(2);
            let id = format!("msix|{}|{}", family, task);
            if !seen_ids.insert(id.clone()) {
                continue;
            }
            let name = pretty_store_name(&family);
            items.push(StartupItem {
                id,
                name,
                command: task,
                clean_path: String::new(),
                location: "Приложение Store".to_string(),
                enabled: state == 2 || state == 4,
                file_exists: true,
                phantom: false,
            });
        }
    }
}

fn normalize_token(value: &str) -> String {
    value
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric())
        .flat_map(|ch| ch.to_lowercase())
        .collect()
}

fn startup_alias(value: &str) -> String {
    value
        .trim()
        .trim_matches('"')
        .to_lowercase()
        .trim_end_matches(".disabled")
        .trim_end_matches(".lnk")
        .trim_end_matches(".exe")
        .to_string()
}

fn remember_name(bucket: &mut HashSet<String>, value: &str) {
    let alias = startup_alias(value);
    if alias.is_empty() {
        return;
    }
    bucket.insert(alias.clone());
    let token = normalize_token(&alias);
    if token.len() >= 4 {
        bucket.insert(token);
    }
}

fn names_match(approved: &str, known: &HashSet<String>) -> bool {
    let alias = startup_alias(approved);
    if alias.is_empty() {
        return false;
    }
    if known.contains(&alias) {
        return true;
    }
    let token = normalize_token(&alias);
    if token.len() >= 4 && known.contains(&token) {
        return true;
    }
    if token.len() < 6 {
        return false;
    }
    known.iter().any(|candidate| {
        let other = if candidate.chars().all(|ch| ch.is_ascii_alphanumeric()) {
            candidate.clone()
        } else {
            normalize_token(candidate)
        };
        other.len() >= 6 && (token.contains(&other) || other.contains(&token))
    })
}

#[cfg(target_os = "windows")]
fn collect_run_value_names() -> HashSet<String> {
    let mut names = HashSet::new();
    let keys = [
        (HKEY_CURRENT_USER, RUN_KEY_PATH, KEY_READ),
        (HKEY_LOCAL_MACHINE, RUN_KEY_PATH, KEY_READ | KEY_WOW64_64KEY),
        (
            HKEY_LOCAL_MACHINE,
            RUN_WOW64_KEY_PATH,
            KEY_READ | KEY_WOW64_64KEY,
        ),
    ];
    for (root, path, access) in keys {
        let Ok(key) = RegKey::predef(root).open_subkey_with_flags(path, access) else {
            continue;
        };
        for item in key.enum_values().filter_map(|entry| entry.ok()) {
            remember_name(&mut names, &item.0);
        }
    }
    names
}

#[cfg(target_os = "windows")]
fn collect_startup_file_names() -> HashSet<String> {
    let mut names = HashSet::new();
    let mut folders = Vec::new();
    if let Ok(appdata) = std::env::var("APPDATA") {
        folders.push(
            Path::new(&appdata)
                .join("Microsoft")
                .join("Windows")
                .join("Start Menu")
                .join("Programs")
                .join("Startup"),
        );
    }
    if let Ok(program_data) =
        std::env::var("PROGRAMDATA").or_else(|_| std::env::var("ALLUSERSPROFILE"))
    {
        folders.push(
            Path::new(&program_data)
                .join("Microsoft")
                .join("Windows")
                .join("Start Menu")
                .join("Programs")
                .join("Startup"),
        );
    }
    for folder in folders {
        let Ok(entries) = std::fs::read_dir(&folder) else {
            continue;
        };
        for entry in entries.flatten() {
            let file_name = entry.file_name().to_string_lossy().to_string();
            if file_name.eq_ignore_ascii_case("desktop.ini") {
                continue;
            }
            remember_name(&mut names, &file_name);
        }
    }
    names
}

#[cfg(target_os = "windows")]
fn walk_task_tree(key: &RegKey, names: &mut HashSet<String>, depth: u8) {
    if depth > 8 {
        return;
    }
    for subkey in key.enum_keys().filter_map(|item| item.ok()) {
        remember_name(names, &subkey);
        if let Ok(child) = key.open_subkey(&subkey) {
            walk_task_tree(&child, names, depth + 1);
        }
    }
}

#[cfg(target_os = "windows")]
fn collect_scheduled_task_names() -> HashSet<String> {
    let mut names = HashSet::new();
    if let Ok(root) = RegKey::predef(HKEY_LOCAL_MACHINE).open_subkey_with_flags(
        r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\Schedule\TaskCache\Tree",
        KEY_READ | KEY_WOW64_64KEY,
    ) {
        walk_task_tree(&root, &mut names, 0);
    }

    let mut cmd = crate::windows_host::system_command("schtasks");
    cmd.args(["/query", "/fo", "csv"]);
    cmd.creation_flags(CREATE_NO_WINDOW);
    if let Ok(output) = cmd.output() {
        if output.status.success() {
            let text = decode_command_output(&output.stdout);
            for line in text.lines().skip(1) {
                let cells = split_csv_line(line);
                let Some(task) = cells.first() else {
                    continue;
                };
                if task.to_lowercase().contains("\\microsoft\\") {
                    continue;
                }
                let short = task.rsplit(['\\', '/']).next().unwrap_or(task);
                remember_name(&mut names, short);
            }
        }
    }
    names
}

fn collect_install_names(dir: &Path, depth: u8, names: &mut HashSet<String>) {
    if depth > 2 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let file_name = entry.file_name().to_string_lossy().to_string();
        let low = file_name.to_lowercase();
        if low.starts_with('.') || low == "common files" || low == "windowsapps" {
            continue;
        }
        remember_name(names, &file_name);
        let path = entry.path();
        if path.is_dir() {
            collect_install_names(&path, depth + 1, names);
        }
    }
}

fn collect_program_names() -> HashSet<String> {
    let mut names = HashSet::new();
    let mut roots = Vec::new();
    for var in [
        "ProgramFiles",
        "ProgramFiles(x86)",
        "LOCALAPPDATA",
        "APPDATA",
    ] {
        if let Ok(value) = std::env::var(var) {
            if !value.is_empty() {
                roots.push(PathBuf::from(value));
            }
        }
    }
    for root in roots {
        collect_install_names(&root, 0, &mut names);
    }
    names
}

#[cfg(target_os = "windows")]
fn append_orphan_approved(items: &mut Vec<StartupItem>, seen_ids: &mut HashSet<String>) {
    let mut known = collect_run_value_names();
    for name in collect_startup_file_names() {
        known.insert(name);
    }
    for name in collect_scheduled_task_names() {
        known.insert(name);
    }
    for name in collect_program_names() {
        known.insert(name);
    }

    let sources = [
        (
            HKEY_CURRENT_USER,
            r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run",
            "HKCU Run",
        ),
        (
            HKEY_LOCAL_MACHINE,
            r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run",
            "HKLM Run",
        ),
        (
            HKEY_LOCAL_MACHINE,
            r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run32",
            "HKLM Run32",
        ),
        (
            HKEY_CURRENT_USER,
            r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\StartupFolder",
            "HKCU StartupFolder",
        ),
        (
            HKEY_LOCAL_MACHINE,
            r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\StartupFolder",
            "HKLM StartupFolder",
        ),
    ];
    for (root, path, label) in sources {
        let Ok(key) = RegKey::predef(root).open_subkey(path) else {
            continue;
        };
        for (name, _value) in key.enum_values().filter_map(|item| item.ok()) {
            if name.trim().is_empty() || names_match(&name, &known) {
                continue;
            }
            let id = format!("approved|{label}|{name}");
            if !seen_ids.insert(id.clone()) {
                continue;
            }
            items.push(StartupItem {
                id,
                name,
                command: String::new(),
                clean_path: String::new(),
                location: "Осиротевшая запись реестра".to_string(),
                enabled: false,
                file_exists: false,
                phantom: true,
            });
        }
    }
}

fn decode_command_output(bytes: &[u8]) -> String {
    let utf16 = bytes.starts_with(&[0xFF, 0xFE])
        || bytes
            .windows(4)
            .take(8)
            .any(|chunk| chunk[1] == 0 && chunk[3] == 0);
    if utf16 {
        let words: Vec<u16> = bytes
            .chunks_exact(2)
            .map(|chunk| u16::from_le_bytes([chunk[0], chunk[1]]))
            .collect();
        return String::from_utf16_lossy(&words)
            .trim_start_matches('\u{feff}')
            .trim()
            .to_string();
    }
    String::from_utf8_lossy(bytes).trim().to_string()
}

fn hidden_powershell(script: &str) -> Result<String, String> {
    let mut cmd = crate::windows_host::system_command("powershell");
    cmd.args(["-NoProfile", "-NonInteractive", "-Command", script]);
    #[cfg(target_os = "windows")]
    cmd.creation_flags(CREATE_NO_WINDOW);
    let output = cmd
        .output()
        .map_err(|e| format!("Не удалось запустить PowerShell: {}", e))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(if stderr.is_empty() {
            "Команда PowerShell завершилась с ошибкой".to_string()
        } else {
            stderr
        });
    }
    Ok(decode_command_output(&output.stdout))
}

#[allow(dead_code)]
fn append_cim_startup(items: &mut Vec<StartupItem>, seen_ids: &mut HashSet<String>) {
    let Ok(text) = hidden_powershell(
        "Get-CimInstance Win32_StartupCommand | Select-Object Name,Command,Location | ConvertTo-Json -Compress",
    ) else {
        return;
    };
    let Ok(value) = serde_json::from_str::<serde_json::Value>(&text) else {
        return;
    };
    let entries = match value {
        serde_json::Value::Array(list) => list,
        other => vec![other],
    };
    for entry in entries {
        let Some(name) = entry.get("Name").and_then(|v| v.as_str()).map(str::trim) else {
            continue;
        };
        if name.is_empty() || name_already_listed(items, name) {
            continue;
        }
        let id = format!("cim|{}", name.to_lowercase());
        if !seen_ids.insert(id.clone()) {
            continue;
        }
        let command = entry
            .get("Command")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let location = entry
            .get("Location")
            .and_then(|v| v.as_str())
            .unwrap_or("Win32_StartupCommand");
        let clean_path = extract_clean_path(&command);
        items.push(StartupItem {
            id,
            name: name.to_string(),
            command,
            file_exists: startup_target_exists(&clean_path),
            clean_path,
            location: format!("CIM · {}", location),
            enabled: true,
            phantom: false,
        });
    }
}

fn split_csv_line(line: &str) -> Vec<String> {
    let mut cells = Vec::new();
    let mut current = String::new();
    let mut quoted = false;
    for ch in line.chars() {
        match ch {
            '"' => quoted = !quoted,
            ',' if !quoted => {
                cells.push(current.trim().to_string());
                current.clear();
            }
            _ => current.push(ch),
        }
    }
    cells.push(current.trim().to_string());
    cells
}

#[allow(dead_code)]
fn append_logon_tasks(items: &mut Vec<StartupItem>, seen_ids: &mut HashSet<String>) {
    let mut cmd = crate::windows_host::system_command("schtasks");
    cmd.args(["/query", "/fo", "csv", "/v"]);
    #[cfg(target_os = "windows")]
    cmd.creation_flags(CREATE_NO_WINDOW);
    let Ok(output) = cmd.output() else {
        return;
    };
    if !output.status.success() {
        return;
    }
    let text = decode_command_output(&output.stdout);
    let mut lines = text.lines();
    let Some(header) = lines.next() else {
        return;
    };
    let columns = split_csv_line(header);
    let name_idx = columns.iter().position(|cell| {
        let low = cell.to_lowercase();
        low.contains("taskname") || low.contains("имя задачи")
    });
    let Some(name_idx) = name_idx else {
        return;
    };
    for line in lines {
        let cells = split_csv_line(line);
        let blob = cells.join(" ").to_lowercase();
        let logon = blob.contains("at logon")
            || blob.contains("at log on")
            || blob.contains("при входе")
            || blob.contains("onlogon");
        if !logon {
            continue;
        }
        let Some(task_name) = cells.get(name_idx).map(|s| s.trim()) else {
            continue;
        };
        if task_name.is_empty() || task_name.to_lowercase().contains("\\microsoft\\") {
            continue;
        }
        let short = task_name.rsplit('\\').next().unwrap_or(task_name);
        if name_already_listed(items, short) {
            continue;
        }
        let id = format!("task|{}", task_name.to_lowercase());
        if !seen_ids.insert(id.clone()) {
            continue;
        }
        items.push(StartupItem {
            id,
            name: short.to_string(),
            command: task_name.to_string(),
            clean_path: String::new(),
            location: "Планировщик · вход в систему".to_string(),
            enabled: !blob.contains("disabled") && !blob.contains("отключено"),
            file_exists: true,
            phantom: false,
        });
    }
}

#[cfg(windows)]
fn rename_startup_file(source: &Path, destination: &Path) -> std::io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows::Win32::Storage::FileSystem::{MOVE_FILE_FLAGS, MoveFileExW};
    use windows::core::PCWSTR;
    let source: Vec<_> = source.as_os_str().encode_wide().chain(Some(0)).collect();
    let destination: Vec<_> = destination
        .as_os_str()
        .encode_wide()
        .chain(Some(0))
        .collect();
    unsafe {
        MoveFileExW(
            PCWSTR(source.as_ptr()),
            PCWSTR(destination.as_ptr()),
            MOVE_FILE_FLAGS(0),
        )
    }
    .map_err(|_| std::io::Error::last_os_error())
}

fn startup_file_exists(path: &Path) -> Result<bool, String> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.is_file() && !is_reparse_meta(&meta) => Ok(true),
        Ok(_) => Err("Запись автозагрузки не является обычным файлом".into()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(err) => Err(err.to_string()),
    }
}

#[cfg(windows)]
fn pin_startup_source_parent(path: &str) -> Result<Vec<std::fs::File>, String> {
    let parent = Path::new(path.trim())
        .parent()
        .ok_or("Каталог автозагрузки недоступен")?;
    cleanup_fs::pin_root(parent)
        .map_err(|err| format!("Не удалось зафиксировать каталог автозагрузки: {err}"))
}

fn toggle_startup_folder_entry_in_dirs(
    raw_base_path: &str,
    enable: bool,
    allowed_dirs: &[PathBuf],
) -> Result<(String, bool), String> {
    #[cfg(windows)]
    let _pinned = pin_startup_source_parent(raw_base_path)?;
    let (base, disabled, file_name) =
        validate_startup_folder_item_paths(raw_base_path, allowed_dirs)?;
    if startup_file_exists(&base)? && startup_file_exists(&disabled)? {
        return Err(
            "Активная и отключённая записи существуют одновременно. Перезапись запрещена.".into(),
        );
    }
    let (from, to) = if enable {
        (&disabled, &base)
    } else {
        (&base, &disabled)
    };
    let moved = startup_file_exists(from)?;
    if moved {
        #[cfg(windows)]
        rename_startup_file(from, to)
            .map_err(|err| format!("Не удалось переключить запись автозагрузки: {err}"))?;
        #[cfg(not(windows))]
        std::fs::rename(from, to)
            .map_err(|err| format!("Не удалось переключить запись автозагрузки: {err}"))?;
    }
    Ok((file_name, moved))
}

#[derive(Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum StartupToggleStatus {
    Applied,
    Unchanged,
    Partial,
    Failed,
    Unconfirmed,
}

#[derive(Serialize)]
struct StartupToggle {
    status: StartupToggleStatus,
    item: Option<StartupItem>,
    detail: Option<String>,
}

struct StartupWriteFailure {
    detail: String,
    prior_change: bool,
}

impl From<String> for StartupWriteFailure {
    fn from(detail: String) -> Self {
        Self {
            detail,
            prior_change: false,
        }
    }
}

impl From<&str> for StartupWriteFailure {
    fn from(detail: &str) -> Self {
        detail.to_owned().into()
    }
}

#[tauri::command]
async fn toggle_startup_item(id: String, enable: bool) -> Result<StartupToggle, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let mut snapshot = STARTUP_SNAPSHOT
            .lock()
            .map_err(|_| "Список автозагрузки недоступен")?;
        let item = verified_startup_item(&snapshot.items, &collect_startup_items(), &id)?;
        let response = if item.enabled == enable {
            StartupToggle {
                status: StartupToggleStatus::Unchanged,
                item: Some(item),
                detail: Some(if enable { "Автозапуск уже включён." } else { "Автозапуск уже отключён." }.into()),
            }
        } else if enable && !item.file_exists {
            StartupToggle {
                status: StartupToggleStatus::Failed,
                item: Some(item),
                detail: Some("Исходный файл отсутствует или недоступен. Сведения для восстановления сохранены.".into()),
            }
        } else {
            toggle_and_verify_startup(
                &mut snapshot,
                &item,
                enable,
                toggle_verified_startup_item,
                collect_startup_items,
            )
        };
        Ok(response)
    })
    .await
    .map_err(|err| format!("Ошибка изменения автозагрузки: {err}"))?
}

fn same_startup_target(before: &StartupItem, after: &StartupItem) -> bool {
    fn strip_disabled(path: &str) -> &str {
        let split = path.len().saturating_sub(".disabled".len());
        if path
            .get(split..)
            .is_some_and(|suffix| suffix.eq_ignore_ascii_case(".disabled"))
        {
            &path[..split]
        } else {
            path
        }
    }
    let same_path = |a: &str, b: &str| {
        a == b
            || (before.id.starts_with("dir|")
                && strip_disabled(a).eq_ignore_ascii_case(strip_disabled(b)))
    };
    before.id == after.id
        && before.location == after.location
        && before.phantom == after.phantom
        && same_path(&before.command, &after.command)
        && same_path(&before.clean_path, &after.clean_path)
}

fn toggle_and_verify_startup(
    snapshot: &mut StartupSnapshot,
    item: &StartupItem,
    enabled: bool,
    apply: impl FnOnce(&StartupItem, bool) -> Result<(), StartupWriteFailure>,
    read: impl FnOnce() -> Vec<StartupItem>,
) -> StartupToggle {
    snapshot.observed_at = None;
    let result = apply(item, enabled);
    let mut current = read().into_iter().filter(|next| next.id == item.id);
    let verified = current
        .next()
        .filter(|next| current.next().is_none() && same_startup_target(item, next));
    if let Some(next) = &verified {
        snapshot.items.insert(item.id.clone(), next.clone());
    } else {
        snapshot.items.remove(&item.id);
    }
    let (status, detail) = match (result, &verified) {
        (Ok(()), Some(next)) if next.enabled == enabled => (StartupToggleStatus::Applied, None),
        (Ok(()), _) => (
            StartupToggleStatus::Unconfirmed,
            Some("Новое состояние не подтверждено.".into()),
        ),
        (Err(error), observed) => {
            let status = if error.prior_change
                || observed
                    .as_ref()
                    .is_some_and(|next| next.enabled != item.enabled)
            {
                StartupToggleStatus::Partial
            } else if observed.is_some() {
                StartupToggleStatus::Failed
            } else {
                StartupToggleStatus::Unconfirmed
            };
            (status, Some(error.detail))
        }
    };
    StartupToggle {
        status,
        item: verified,
        detail,
    }
}

fn toggle_verified_startup_item(
    item: &StartupItem,
    enable: bool,
) -> Result<(), StartupWriteFailure> {
    let id = item.id.as_str();
    if id.starts_with("approved|") {
        return Err(
            "Осиротевшую запись реестра нельзя переключить — её можно только удалить".into(),
        );
    }

    if let Some(base_path) = id.strip_prefix("dir|") {
        let (file_name, moved) =
            toggle_startup_folder_entry_in_dirs(base_path, enable, &allowed_startup_folders())?;
        if enable {
            #[cfg(target_os = "windows")]
            {
                let folder_approved = r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\StartupFolder";
                let hive = if item.location == "Общая автозагрузка" {
                    HKEY_LOCAL_MACHINE
                } else {
                    HKEY_CURRENT_USER
                };
                restore_startup_approved_if_disabled(hive, folder_approved, &file_name, None)
                    .map_err(|detail| StartupWriteFailure {
                        detail,
                        prior_change: moved,
                    })?;
            }
        }
        return Ok(());
    }

    #[cfg(target_os = "windows")]
    if let Some(rest) = id.strip_prefix("msix|") {
        let mut parts = rest.splitn(2, '|');
        let family = parts.next().ok_or("Не указано приложение Store")?;
        let task = parts.next().ok_or("Не указана задача Store")?;
        if [family, task]
            .iter()
            .any(|part| part.is_empty() || part.contains(['\\', '/', '|', '\0']))
        {
            return Err("Недопустимый идентификатор задачи Store".into());
        }
        let task_path = format!(
            r"Software\Classes\Local Settings\Software\Microsoft\Windows\CurrentVersion\AppModel\SystemAppData\{family}\StartupTasks\{task}"
        );
        let transaction = winreg::transaction::Transaction::new().map_err(|err| err.to_string())?;
        let key = RegKey::predef(HKEY_CURRENT_USER)
            .open_subkey_transacted_with_flags(&task_path, &transaction, KEY_READ | KEY_SET_VALUE)
            .map_err(|e| format!("Не удалось открыть задачу автозапуска Store: {e}"))?;
        verify_msix_state(&key, item.enabled)?;
        let next_state: u32 = if enable { 2 } else { 1 };
        key.set_value("State", &next_state)
            .map_err(|e| format!("Не удалось изменить состояние задачи Store: {e}"))?;
        transaction.commit().map_err(|err| err.to_string())?;
        return Ok(());
    }

    #[cfg(target_os = "windows")]
    if let Some(rest) = id.strip_prefix("reg|") {
        let mut parts = rest.splitn(2, '|');
        let source_tag = parts.next().ok_or("Некорректный ID записи реестра")?;
        parts.next().ok_or("Не указано имя параметра реестра")?;
        let value_name = item.name.as_str();

        let (active_root, active_subkey, approved_root, approved_subkey) = match source_tag {
            "HKCU_RUN" => (
                HKEY_CURRENT_USER,
                RUN_KEY_PATH,
                HKEY_CURRENT_USER,
                r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run",
            ),
            "HKLM_RUN" => (
                HKEY_LOCAL_MACHINE,
                RUN_KEY_PATH,
                HKEY_LOCAL_MACHINE,
                r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run",
            ),
            "HKLM_WOW64_RUN" => (
                HKEY_LOCAL_MACHINE,
                RUN_WOW64_KEY_PATH,
                HKEY_LOCAL_MACHINE,
                r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run32",
            ),
            _ => return Err(format!("Неизвестный источник реестра: {}", source_tag).into()),
        };

        move_verified_run_value(
            active_root,
            active_subkey,
            approved_root,
            approved_subkey,
            source_tag,
            value_name,
            &item.command,
            enable,
        )?;

        return Ok(());
    }

    Err("Данный тип записи автозагрузки не поддерживает переключение".into())
}

#[cfg(windows)]
#[allow(clippy::too_many_arguments)]
fn move_verified_run_value(
    hive: winreg::HKEY,
    active_path: &str,
    approval_hive: winreg::HKEY,
    approval_path: &str,
    source: &str,
    name: &str,
    command: &str,
    enable: bool,
) -> Result<(), String> {
    use startup::RunStep;
    use winreg::{RegValue, transaction::Transaction, types::FromRegValue};

    let transaction = Transaction::new().map_err(|err| err.to_string())?;
    let hive = RegKey::predef(hive);
    let flags = KEY_READ | KEY_SET_VALUE | KEY_WOW64_64KEY;
    let backup_path = format!(r"{NEXUS_DISABLED_REG_BASE}\{source}");
    let read = |path: &str| -> Result<_, String> {
        let key = match hive.open_subkey_transacted_with_flags(path, &transaction, flags) {
            Ok(key) => key,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(err) => {
                return Err(startup_registry_error(
                    "Не удалось открыть раздел автозагрузки",
                    err,
                ));
            }
        };
        match key.get_raw_value(name) {
            Ok(value) if matches!(value.vtype, RegType::REG_SZ | RegType::REG_EXPAND_SZ) => {
                Ok(Some((key, value)))
            }
            Ok(_) => Err("Формат записи автозагрузки не поддерживается. Данные сохранены.".into()),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(err) => Err(startup_registry_error(
                "Не удалось прочитать запись автозагрузки",
                err,
            )),
        }
    };
    let active = read(active_path)?;
    let backup = read(&backup_path)?;
    let legacy = if source == "HKCU_RUN" {
        read(NEXUS_DISABLED_REG_BASE)?
    } else {
        None
    };
    fn raw(entry: &Option<(RegKey, RegValue)>) -> Option<&RegValue> {
        entry.as_ref().map(|(_, value)| value)
    }
    let change = startup::plan_run(raw(&active), raw(&backup), raw(&legacy), enable, |value| {
        String::from_reg_value(value).is_ok_and(|current| current == command)
    })?;

    change.apply(|step| -> Result<(), String> {
        match step {
            RunStep::WriteActive => {
                let original = raw(&backup)
                    .or(raw(&legacy))
                    .ok_or("Резервная запись требует восстановления.")?;
                let (run, _) = hive
                    .create_subkey_transacted_with_flags(active_path, &transaction, flags)
                    .map_err(|err| {
                        startup_registry_error("Не удалось открыть Run для восстановления", err)
                    })?;
                // A separately opened transaction cannot authorize replacing a newly appeared value.
                match run.get_raw_value(name) {
                    Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
                    Ok(_) => return Err("Запись Run появилась извне. Обновите список.".into()),
                    Err(err) => {
                        return Err(startup_registry_error("Не удалось подтвердить Run", err));
                    }
                }
                run.set_raw_value(name, original)
                    .map_err(|err| startup_registry_error("Не удалось восстановить Run", err))
            }
            RunStep::Approve => restore_startup_approved_if_disabled(
                approval_hive,
                approval_path,
                name,
                Some(&transaction),
            ),
            RunStep::RetireCopies => {
                for (key, _) in [&backup, &legacy].into_iter().filter_map(Option::as_ref) {
                    key.delete_value(name).map_err(|err| {
                        startup_registry_error("Восстановление не завершено", err)
                    })?;
                }
                Ok(())
            }
            RunStep::SaveCopy => {
                let original = raw(&active).ok_or("Активная запись Run отсутствует.")?;
                let (key, _) = hive
                    .create_subkey_transacted_with_flags(&backup_path, &transaction, flags)
                    .map_err(|err| {
                        startup_registry_error("Не удалось открыть резервный раздел", err)
                    })?;
                match key.get_raw_value(name) {
                    Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
                    Ok(_) => return Err("Резервная запись изменилась. Обновите список.".into()),
                    Err(err) => {
                        return Err(startup_registry_error(
                            "Не удалось проверить резервную запись",
                            err,
                        ));
                    }
                }
                key.set_raw_value(name, original).map_err(|err| {
                    startup_registry_error("Не удалось сохранить резервную запись", err)
                })
            }
            RunStep::RemoveActive => {
                let (run, _) = active.as_ref().ok_or("Активная запись Run отсутствует.")?;
                run.delete_value(name)
                    .map_err(|err| startup_registry_error("Не удалось отключить запись Run", err))
            }
        }
    })?;
    drop((active, backup, legacy));
    transaction
        .commit()
        .map_err(|err| startup_registry_error("Изменения автозагрузки не сохранены", err))
}

#[cfg(windows)]
fn startup_registry_error(context: &str, error: std::io::Error) -> String {
    if error.kind() == std::io::ErrorKind::PermissionDenied {
        format!("{context}. Недостаточно прав.")
    } else {
        format!("{context}: {error}")
    }
}

fn startup_target_exists(clean_path: &str) -> bool {
    if clean_path.is_empty() {
        return false;
    }
    let path = Path::new(clean_path);
    if !path.exists() {
        return false;
    }
    if startup::is_shortcut(path) {
        return shortcut_target(path).is_some_and(|target| Path::new(&target).exists());
    }
    true
}

fn shortcut_target(path: &Path) -> Option<String> {
    let bytes = startup::shortcut_bytes(path)?;
    let raw = parse_shell_link_target(&bytes)
        .or_else(|| startup::link_string(&bytes, 0x08))
        .or_else(|| startup::shell_link_path(path))
        .or_else(|| find_embedded_path(&bytes))?;
    startup::link_path(path, &raw).map(|path| path.to_string_lossy().into_owned())
}

fn read_cstr(bytes: &[u8], offset: usize) -> Option<String> {
    if offset == 0 || offset >= bytes.len() {
        return None;
    }
    let end = bytes[offset..]
        .iter()
        .position(|byte| *byte == 0)
        .map(|pos| offset + pos)?;
    let text = String::from_utf8_lossy(&bytes[offset..end])
        .trim()
        .to_string();
    if text.len() > 3 { Some(text) } else { None }
}

fn read_utf16_cstr(bytes: &[u8], offset: usize) -> Option<String> {
    if offset == 0 || offset + 2 > bytes.len() {
        return None;
    }
    let mut units = Vec::new();
    let mut cursor = offset;
    while cursor + 1 < bytes.len() {
        let unit = u16::from_le_bytes([bytes[cursor], bytes[cursor + 1]]);
        if unit == 0 {
            break;
        }
        units.push(unit);
        cursor += 2;
        if units.len() > 1024 {
            break;
        }
    }
    let text = String::from_utf16_lossy(&units).trim().to_string();
    if text.len() > 3 { Some(text) } else { None }
}

fn parse_shell_link_target(bytes: &[u8]) -> Option<String> {
    if bytes.len() < 0x4C || read_u32(bytes, 0)? < 0x4C {
        return None;
    }
    let flags = read_u32(bytes, 0x14)?;
    let mut offset = 0x4Cusize;
    if flags & 0x1 != 0 {
        let id_size = u16::from_le_bytes(bytes.get(offset..offset + 2)?.try_into().ok()?) as usize;
        offset = offset.checked_add(2 + id_size)?;
    }
    if flags & 0x2 == 0 || offset + 28 > bytes.len() {
        return None;
    }
    let info = &bytes[offset..];
    let header_size = read_u32(info, 4)? as usize;
    let info_flags = read_u32(info, 8)?;
    let mut target = None;
    if info_flags & 0x1 != 0 {
        target = read_cstr(info, read_u32(info, 16)? as usize);
        if header_size >= 0x24 {
            if let Some(wide) = read_utf16_cstr(info, read_u32(info, 28)? as usize) {
                target = Some(wide);
            }
        }
        let suffix_off = read_u32(info, 24).unwrap_or(0) as usize;
        if let Some(suffix) = read_cstr(info, suffix_off) {
            if let Some(base) = target.as_mut() {
                if !base
                    .to_ascii_lowercase()
                    .ends_with(&suffix.to_ascii_lowercase())
                {
                    if !base.ends_with('\\') && !suffix.starts_with('\\') {
                        base.push('\\');
                    }
                    base.push_str(&suffix);
                }
            }
        }
    }
    target
        .filter(|value| value.contains(":\\") || value.contains(":/") || value.starts_with("\\\\"))
}

fn find_slice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

fn is_path_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric()
        || matches!(
            byte,
            b'\\'
                | b'/'
                | b':'
                | b'.'
                | b' '
                | b'('
                | b')'
                | b'-'
                | b'_'
                | b'&'
                | b'\''
                | b'['
                | b']'
                | b'+'
                | b','
                | b'~'
        )
}

fn find_embedded_path(bytes: &[u8]) -> Option<String> {
    let lower: Vec<u8> = bytes
        .iter()
        .copied()
        .map(|byte| byte.to_ascii_lowercase())
        .collect();
    for ext in [b".exe".as_slice(), b".bat", b".cmd", b".com"] {
        let mut from = 0usize;
        while let Some(rel) = find_slice(&lower[from..], ext) {
            let end = from + rel + ext.len();
            let mut start = end - ext.len();
            while start > 0 && is_path_byte(bytes[start - 1]) {
                start -= 1;
            }
            if end - start > 5 {
                let text = String::from_utf8_lossy(&bytes[start..end])
                    .trim()
                    .to_string();
                if text.contains(":\\") || text.contains(":/") {
                    return Some(text);
                }
            }
            from = end;
        }
    }

    let mut index = 2usize;
    while index + 3 < bytes.len() {
        if bytes[index] == b':'
            && bytes[index + 1] == 0
            && (bytes[index + 2] == b'\\' || bytes[index + 2] == b'/')
            && bytes[index + 3] == 0
            && bytes[index - 1] == 0
            && bytes[index - 2].is_ascii_alphabetic()
        {
            let start = index - 2;
            let mut end = start;
            while end + 1 < bytes.len() && bytes[end + 1] == 0 && is_path_byte(bytes[end]) {
                end += 2;
            }
            if end > start + 8 {
                let units: Vec<u16> = bytes[start..end]
                    .chunks_exact(2)
                    .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
                    .collect();
                let text = String::from_utf16_lossy(&units);
                let low = text.to_ascii_lowercase();
                if low.contains(".exe") || low.ends_with(".bat") || low.ends_with(".cmd") {
                    return Some(text);
                }
            }
        }
        index += 1;
    }
    None
}

fn startup_delete_error(err: &std::io::Error) -> String {
    if err.kind() == std::io::ErrorKind::PermissionDenied {
        "Для удаления системной записи требуются права Администратора (кнопка в шапке)".to_string()
    } else {
        format!("Не удалось удалить запись: {err}")
    }
}

fn delete_registry_value(root: winreg::HKEY, subkey: &str, name: &str) -> Result<(), String> {
    let key = RegKey::predef(root)
        .open_subkey_with_flags(subkey, KEY_SET_VALUE)
        .map_err(|e| startup_delete_error(&e))?;
    key.delete_value(name).map_err(|e| startup_delete_error(&e))
}

fn remove_startup_folder_entry_in_dirs(
    raw_base_path: &str,
    allowed_dirs: &[PathBuf],
) -> Result<String, String> {
    #[cfg(windows)]
    let _pinned = pin_startup_source_parent(raw_base_path)?;
    let (base_path, disabled_path, file_name) =
        validate_startup_folder_item_paths(raw_base_path, allowed_dirs)?;
    let active = startup_file_exists(&base_path)?;
    let dormant = startup_file_exists(&disabled_path)?;
    if active && dormant {
        return Err("Найдены две записи с одинаковым именем. Удаление остановлено.".into());
    }
    let target = if active {
        &base_path
    } else if dormant {
        &disabled_path
    } else {
        return Err("Файл автозагрузки больше не существует".into());
    };
    #[cfg(windows)]
    cleanup_fs::delete_verified_file(
        target,
        _pinned.last().ok_or("Каталог автозагрузки недоступен")?,
    )
    .map_err(|err| format!("Не удалось удалить файл автозапуска: {err}"))?;
    #[cfg(not(windows))]
    std::fs::remove_file(target)
        .map_err(|err| format!("Не удалось удалить файл автозапуска: {err}"))?;
    Ok(file_name)
}

#[tauri::command]
async fn remove_startup_entry(entry_id: String) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        let mut snapshot = STARTUP_SNAPSHOT
            .lock()
            .map_err(|_| "Список автозагрузки недоступен")?;
        let item = verified_startup_item(&snapshot.items, &collect_startup_items(), &entry_id)?;
        remove_verified_startup_entry(&item)?;
        snapshot.items.remove(&entry_id);
        snapshot.observed_at = None;
        Ok(())
    })
    .await
    .map_err(|err| format!("Ошибка удаления записи автозагрузки: {err}"))?
}

fn remove_verified_startup_entry(item: &StartupItem) -> Result<(), String> {
    let source = item.location.as_str();
    let entry_id = item.id.as_str();
    if entry_id.is_empty() {
        return Err("Не указана запись автозагрузки".to_string());
    }

    if let Some(base_path) = entry_id.strip_prefix("dir|") {
        let file_name = remove_startup_folder_entry_in_dirs(base_path, &allowed_startup_folders())?;
        settings::record_startup_removal(entry_id, source);
        let _ = delete_registry_value(
            HKEY_CURRENT_USER,
            r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\StartupFolder",
            &file_name,
        );
        return Ok(());
    }

    #[cfg(target_os = "windows")]
    if let Some(rest) = entry_id.strip_prefix("reg|") {
        let mut parts = rest.splitn(2, '|');
        let source_tag = parts.next().ok_or("Некорректный ID записи реестра")?;
        parts.next().ok_or("Не указано имя параметра реестра")?;
        let value_name = item.name.as_str();
        let (active_root, active_subkey, approved_root, approved_subkey) = match source_tag {
            "HKCU_RUN" => (
                HKEY_CURRENT_USER,
                RUN_KEY_PATH,
                HKEY_CURRENT_USER,
                r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run",
            ),
            "HKLM_RUN" => (
                HKEY_LOCAL_MACHINE,
                RUN_KEY_PATH,
                HKEY_LOCAL_MACHINE,
                r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run",
            ),
            "HKLM_WOW64_RUN" => (
                HKEY_LOCAL_MACHINE,
                RUN_WOW64_KEY_PATH,
                HKEY_LOCAL_MACHINE,
                r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run32",
            ),
            _ => return Err(format!("Неизвестный источник реестра: {source_tag}")),
        };
        let backup_path = format!(r"{NEXUS_DISABLED_REG_BASE}\{source_tag}");
        let hive = RegKey::predef(active_root);
        let mut removed = false;
        for key_path in [
            Some(active_subkey),
            Some(backup_path.as_str()),
            (source_tag == "HKCU_RUN").then_some(NEXUS_DISABLED_REG_BASE),
        ]
        .into_iter()
        .flatten()
        {
            let key = match hive
                .open_subkey_with_flags(key_path, KEY_READ | KEY_SET_VALUE | KEY_WOW64_64KEY)
            {
                Ok(key) => key,
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => continue,
                Err(err) => return Err(startup_delete_error(&err)),
            };
            match key.get_value::<String, _>(value_name) {
                Ok(current) if current == item.command => {
                    key.delete_value(value_name)
                        .map_err(|err| startup_delete_error(&err))?;
                    removed = true;
                    break;
                }
                Ok(_) => {
                    return Err(
                        "Содержимое записи автозагрузки изменилось. Обновите список.".into(),
                    );
                }
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
                Err(err) => return Err(startup_delete_error(&err)),
            }
        }
        if !removed {
            return Err("Запись автозагрузки отсутствует".into());
        }
        let _ = delete_registry_value(approved_root, approved_subkey, value_name);
        settings::record_startup_removal(entry_id, source);
        return Ok(());
    }

    #[cfg(target_os = "windows")]
    if let Some(rest) = entry_id.strip_prefix("approved|") {
        let mut parts = rest.splitn(2, '|');
        let label = parts.next().unwrap_or("");
        let value_name = parts.next().ok_or("Не указано имя битой записи")?;
        let hive = if label.contains("HKLM") {
            HKEY_LOCAL_MACHINE
        } else {
            HKEY_CURRENT_USER
        };
        let subkey = if label.contains("Run32") {
            r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run32"
        } else if label.contains("StartupFolder") {
            r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\StartupFolder"
        } else {
            r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run"
        };
        delete_registry_value(hive, subkey, value_name)?;
        settings::record_startup_removal(entry_id, source);
        return Ok(());
    }

    #[cfg(target_os = "windows")]
    if let Some(rest) = entry_id.strip_prefix("msix|") {
        let mut parts = rest.splitn(2, '|');
        let family = parts.next().ok_or("Не указано приложение Store")?;
        let task = parts.next().ok_or("Не указана задача Store")?;
        if [family, task]
            .iter()
            .any(|part| part.is_empty() || part.contains(['\\', '/', '|', '\0']))
        {
            return Err("Недопустимый идентификатор задачи Store".into());
        }
        let parent = format!(
            r"Software\Classes\Local Settings\Software\Microsoft\Windows\CurrentVersion\AppModel\SystemAppData\{family}\StartupTasks"
        );
        let transaction = winreg::transaction::Transaction::new().map_err(|err| err.to_string())?;
        let parent = RegKey::predef(HKEY_CURRENT_USER)
            .open_subkey_transacted_with_flags(&parent, &transaction, KEY_READ | KEY_WRITE)
            .map_err(|err| format!("Не удалось открыть раздел задач Store: {err}"))?;
        let key = parent
            .open_subkey_transacted(task, &transaction)
            .map_err(|err| format!("Не удалось открыть задачу Store: {err}"))?;
        verify_msix_state(&key, item.enabled)?;
        parent
            .delete_subkey_transacted(task, &transaction)
            .map_err(|err| format!("Не удалось удалить задачу Store: {err}"))?;
        transaction.commit().map_err(|err| err.to_string())?;
        settings::record_startup_removal(entry_id, source);
        return Ok(());
    }

    Err(format!("Неизвестный формат записи автозагрузки ({source})"))
}

#[cfg(windows)]
fn verify_msix_state(key: &RegKey, previously_enabled: bool) -> Result<(), String> {
    let state = key
        .get_value::<u32, _>("State")
        .map_err(|err| format!("Windows не предоставила состояние задачи Store: {err}"))?;
    verify_msix_state_value(state, previously_enabled)
}

fn verify_msix_state_value(state: u32, previously_enabled: bool) -> Result<(), String> {
    if state > 2 {
        return Err(
            "Задача Store управляется политикой Windows или имеет неизвестное состояние".into(),
        );
    }
    if (state == 2) != previously_enabled {
        return Err("Состояние задачи Store изменилось. Обновите список.".into());
    }
    Ok(())
}

#[test]
fn msix_policy_and_stale_targets_cannot_be_mutated() {
    assert!(verify_msix_state_value(0, false).is_ok());
    assert!(verify_msix_state_value(1, false).is_ok());
    assert!(verify_msix_state_value(2, true).is_ok());
    assert!(verify_msix_state_value(2, false).is_err());
    assert!(verify_msix_state_value(3, false).is_err());
    assert!(verify_msix_state_value(4, true).is_err());
}

fn explorer_display_path(path: &Path) -> String {
    let resolved = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let mut shown = resolved.display().to_string();
    if let Some(stripped) = shown.strip_prefix(r"\\?\") {
        shown = stripped.to_string();
    }
    if let Some(unc) = shown.strip_prefix(r"UNC\") {
        shown = format!(r"\\{unc}");
    }
    shown
}

fn spawn_explorer_select(shown: &str) -> Result<(), String> {
    let mut cmd = crate::windows_host::system_command("explorer");
    #[cfg(target_os = "windows")]
    cmd.raw_arg(format!("/select,\"{shown}\""));
    #[cfg(not(target_os = "windows"))]
    cmd.arg(shown);
    cmd.spawn().map_err(|e| e.to_string())?;
    Ok(())
}

fn spawn_explorer_folder(shown: &str) -> Result<(), String> {
    let mut cmd = crate::windows_host::system_command("explorer");
    #[cfg(target_os = "windows")]
    cmd.raw_arg(format!("\"{shown}\""));
    #[cfg(not(target_os = "windows"))]
    cmd.arg(shown);
    cmd.spawn().map_err(|e| e.to_string())?;
    Ok(())
}

#[tauri::command]
fn open_item_location(path: String) -> Result<(), String> {
    let cleaned = sanitize_launch_path(&path);
    if cleaned.is_empty() {
        return Err("Путь к файлу пуст".to_string());
    }

    let path_buf = PathBuf::from(&cleaned);
    if path_buf.is_dir() {
        return spawn_explorer_folder(&explorer_display_path(&path_buf));
    }
    if path_buf.exists() {
        return spawn_explorer_select(&explorer_display_path(&path_buf));
    }

    if let Some(parent) = path_buf.parent() {
        if parent.as_os_str().len() > 0 && parent.exists() {
            return spawn_explorer_folder(&explorer_display_path(parent));
        }
    }

    Err(format!("Файл не найден: {cleaned}"))
}

fn system_drive_prefix() -> String {
    let raw = std::env::var("SystemDrive")
        .unwrap_or_else(|_| "C:".to_string())
        .trim()
        .to_uppercase();
    if raw.len() >= 2 && raw.as_bytes()[1] == b':' {
        raw[..2].to_string()
    } else {
        "C:".to_string()
    }
}

fn system_drive_space_gb(disks: &Disks) -> (u64, u64) {
    let sys_prefix = system_drive_prefix();
    let matched = disks
        .iter()
        .find(|disk| {
            let mount = disk.mount_point().to_string_lossy().to_uppercase();
            mount.starts_with(&sys_prefix)
        })
        .or_else(|| disks.first());

    matched
        .map(|disk| {
            (
                disk.available_space() / 1024 / 1024 / 1024,
                disk.total_space() / 1024 / 1024 / 1024,
            )
        })
        .unwrap_or((0, 0))
}

// Возвращает список доступных дисков системы (C:\, D:\ и т.д.) с их общим и свободным объёмом
#[tauri::command]
async fn get_available_drives() -> Result<Vec<DriveVolumeInfo>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let disks = Disks::new_with_refreshed_list();
        let mut drives: Vec<DriveVolumeInfo> = Vec::new();

        for disk in disks.iter() {
            let mount = disk.mount_point().to_string_lossy().to_string();
            if !mount.is_empty()
                && !drives
                    .iter()
                    .any(|d| d.mount_point.eq_ignore_ascii_case(&mount))
            {
                drives.push(DriveVolumeInfo {
                    mount_point: mount,
                    total_bytes: disk.total_space(),
                    available_bytes: disk.available_space(),
                });
            }
        }

        drives.sort_by(|a, b| a.mount_point.cmp(&b.mount_point));
        if drives.is_empty() {
            drives.push(DriveVolumeInfo {
                mount_point: format!("{}\\", system_drive_prefix()),
                total_bytes: 0,
                available_bytes: 0,
            });
        }
        Ok(drives)
    })
    .await
    .map_err(|e| format!("Ошибка потока чтения томов: {e}"))?
}

fn classify_extension(ext: &str) -> &'static str {
    match ext {
        "mp4" | "mkv" | "avi" | "mov" | "wmv" | "webm" | "m4v" | "flv" => "Видео",
        "zip" | "rar" | "7z" | "tar" | "gz" | "iso" | "vhd" | "vhdx" | "xz" | "bz2" => {
            "Архивы и образы"
        }
        "exe" | "dll" | "msi" | "pak" | "bin" | "cab" | "sys" | "vpk" | "uasset" | "upk" => {
            "Игры и софт"
        }
        "mp3" | "flac" | "wav" | "ogg" | "m4a" | "aac" | "wma" => "Аудио",
        "pdf" | "docx" | "doc" | "xlsx" | "xls" | "pptx" | "ppt" | "txt" | "md" | "rtf" | "csv" => {
            "Документы"
        }
        _ => "Прочее",
    }
}

const SCAN_ENUMERATION: usize = 0;
const SCAN_METADATA: usize = 1;
const SCAN_COUNT: usize = 2;
const SCAN_AGGREGATION: usize = 3;
const SCAN_TREE: usize = 4;

const MAX_INDEX_OBJECTS: u64 = 250_000;
const MAX_INDEX_ESTIMATED_BYTES: u64 = 64 * 1024 * 1024;
const MAX_INDEX_DEPTH: usize = 64;

struct IndexBudget {
    objects: AtomicU64,
    estimated_bytes: AtomicU64,
}

impl Default for IndexBudget {
    fn default() -> Self {
        Self {
            objects: AtomicU64::new(MAX_INDEX_OBJECTS),
            estimated_bytes: AtomicU64::new(MAX_INDEX_ESTIMATED_BYTES),
        }
    }
}

impl IndexBudget {
    fn reserve(&self, name: &std::ffi::OsStr) -> bool {
        // Allow space for the record plus the temporary directory path and allocator overhead.
        let cost = 192 + name.len() as u64 * 3;
        self.objects
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_sub(1))
            .is_ok()
            && self
                .estimated_bytes
                .try_update(Ordering::Relaxed, Ordering::Relaxed, |n| {
                    n.checked_sub(cost)
                })
                .is_ok()
    }
}

struct ScanShared {
    budget: IndexBudget,
    folders: AtomicU64,
    excluded: AtomicU64,
    profiling: bool,
    timings_ns: [AtomicU64; 5],
    files: AtomicU64,
    bytes: AtomicU64,
    cats: [AtomicU64; 6],
    top: Mutex<BinaryHeap<Reverse<(u64, String, String, String)>>>,
    top_floor: AtomicU64,
    skipped_dirs: AtomicU64,
    access_denied_dirs: AtomicU64,
    skipped_files: AtomicU64,
    skipped_samples: Mutex<Vec<String>>,
    issues: [AtomicU64; storage_index::ScanIssue::ALL.len()],
    issue_samples: [Mutex<Vec<String>>; storage_index::ScanIssue::ALL.len()],
}

fn record_scan_issue(
    shared: &ScanShared,
    reason: storage_index::ScanIssue,
    path: impl FnOnce() -> PathBuf,
) {
    let index = reason as usize;
    let total = shared.issues[index].fetch_add(1, Ordering::Relaxed);
    if total < 512
        && let Ok(mut entries) = shared.issue_samples[index].lock()
    {
        entries.push(path().to_string_lossy().into_owned());
    }
}

fn record_skipped_sample(shared: &ScanShared, path: &Path, is_permission_denied: bool) {
    if is_permission_denied {
        shared.access_denied_dirs.fetch_add(1, Ordering::Relaxed);
    }
    if let Ok(mut samples) = shared.skipped_samples.lock() {
        if samples.len() < 5 {
            let text = path.to_string_lossy().into_owned();
            if !samples.iter().any(|existing| existing == &text) {
                samples.push(text);
            }
        }
    }
}

fn skip_scan_name(name: &str) -> bool {
    name.eq_ignore_ascii_case("$Recycle.Bin")
        || name.eq_ignore_ascii_case("System Volume Information")
        || name.eq_ignore_ascii_case("Recovery")
        || name.eq_ignore_ascii_case("hiberfil.sys")
        || name.eq_ignore_ascii_case("pagefile.sys")
}

fn metadata_is_reparse(meta: &std::fs::Metadata) -> bool {
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0000_0400;
        return meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0;
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = meta;
        false
    }
}

fn content_label(path: &str) -> String {
    let folders: Vec<String> = Path::new(path)
        .components()
        .filter_map(|component| match component {
            std::path::Component::Normal(value) => Some(value.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect();
    if folders.len() < 2 {
        return String::new();
    }
    let lower: Vec<String> = folders.iter().map(|part| part.to_lowercase()).collect();
    let mut best: Option<(u8, usize)> = None;
    let consider = |best: &mut Option<(u8, usize)>, rank: u8, at: usize| {
        if at + 1 < folders.len() && (best.map(|(prev, _)| rank > prev).unwrap_or(true)) {
            *best = Some((rank, at));
        }
    };
    for index in 0..lower.len() {
        if lower[index] == "steamapps" && lower.get(index + 1).map(String::as_str) == Some("common")
        {
            consider(&mut best, 100, index + 2);
        }
        if lower[index] == "gog galaxy" && lower.get(index + 1).map(String::as_str) == Some("games")
        {
            consider(&mut best, 90, index + 2);
        }
        if matches!(lower[index].as_str(), "gog games" | "epic games") {
            consider(&mut best, 85, index + 1);
        }
        if lower[index] == "riot games" {
            consider(&mut best, 80, index + 1);
        }
        if lower[index] == "games" {
            consider(&mut best, 70, index + 1);
        }
        if matches!(
            lower[index].as_str(),
            "program files" | "program files (x86)"
        ) {
            consider(&mut best, 40, index + 1);
        }
    }
    if let Some((_, at)) = best {
        if let Some(name) = folders.get(at) {
            return name.clone();
        }
    }
    folders.first().cloned().unwrap_or_default()
}

fn category_index(ext: &str) -> usize {
    match classify_extension(ext) {
        "Видео" => 0,
        "Игры и софт" => 1,
        "Архивы и образы" => 2,
        "Аудио" => 3,
        "Документы" => 4,
        _ => 5,
    }
}

fn push_top_file(shared: &ScanShared, size: u64, path: String, name: String, ext: String) {
    if size == 0 {
        return;
    }
    let floor = shared.top_floor.load(Ordering::Relaxed);
    if floor > 0 && size <= floor {
        return;
    }
    let Ok(mut heap) = shared.top.lock() else {
        return;
    };
    if heap.len() >= 100 {
        if let Some(smallest) = heap.peek() {
            if size <= smallest.0.0 {
                shared.top_floor.store(smallest.0.0, Ordering::Relaxed);
                return;
            }
        }
    }
    heap.push(Reverse((size, path, name, ext)));
    if heap.len() > 100 {
        heap.pop();
    }
    if heap.len() >= 100 {
        if let Some(smallest) = heap.peek() {
            shared.top_floor.store(smallest.0.0, Ordering::Relaxed);
        }
    }
}

fn timed_scan_step<T>(enabled: bool, sum: &mut u64, work: impl FnOnce() -> T) -> T {
    if !enabled {
        return work();
    }
    let start = Instant::now();
    let result = work();
    *sum += start.elapsed().as_nanos() as u64;
    result
}

/// Параллельный обход без повторного запроса атрибутов безопасности.
/// Размер берётся из записи каталога, символические ссылки и точки повторной обработки не раскрываются.
fn scan_worker_loop(
    path: &Path,
    depth: usize,
    parent: Option<&std::fs::File>,
    shared: &ScanShared,
    token: &AtomicBool,
) -> storage_index::ScannedFolder {
    use storage_index::{ScanIssue, ScannedFile, ScannedFolder, unix_ms};
    let mut folder = ScannedFolder {
        name: path.file_name().map(Box::from).unwrap_or_default(),
        ..Default::default()
    };
    if token.load(Ordering::Relaxed) {
        return folder;
    }

    if depth > MAX_INDEX_DEPTH {
        folder.incomplete = true;
        shared.skipped_dirs.fetch_add(1, Ordering::Relaxed);
        record_scan_issue(shared, ScanIssue::Budget, || path.to_path_buf());
        return folder;
    }

    let mut times = [0; 5];
    let profile = shared.profiling;
    let mut pinned = None;
    let mut entries = match timed_scan_step(profile, &mut times[SCAN_ENUMERATION], || {
        #[cfg(windows)]
        let metadata = {
            let handle = match parent {
                Some(parent) => cleanup_fs::open_storage_subdirectory(path, parent)?,
                None => cleanup_fs::pin_directories(path, true)?
                    .pop()
                    .ok_or_else(std::io::Error::last_os_error)?,
            };
            let metadata = handle.metadata()?;
            pinned = Some(handle);
            metadata
        };
        #[cfg(not(windows))]
        let metadata = {
            let _ = parent;
            std::fs::symlink_metadata(path)?
        };
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            if metadata.file_attributes() & (0x1000 | 0x40000 | 0x400000) != 0 {
                return Err(std::io::Error::other(
                    "Каталог недоступен без загрузки данных",
                ));
            }
        }
        if metadata_is_reparse(&metadata) || metadata.is_symlink() || !metadata.is_dir() {
            return Err(std::io::Error::other("Каталог заменён или перенаправлен"));
        }
        folder.modified_ms = metadata.modified().ok().map(unix_ms);
        std::fs::read_dir(path)
    }) {
        Ok(rd) => rd,
        Err(err) => {
            if !token.load(Ordering::Relaxed) {
                let denied = err.kind() == std::io::ErrorKind::PermissionDenied;
                folder.incomplete = !denied;
                folder.empty_status = storage_intelligence::insights::indexed_empty(&folder);
                shared.skipped_dirs.fetch_add(1, Ordering::Relaxed);
                record_skipped_sample(shared, path, denied);
                record_scan_issue(
                    shared,
                    if denied {
                        ScanIssue::Access
                    } else {
                        ScanIssue::Read
                    },
                    || path.to_path_buf(),
                );
            }
            return folder;
        }
    };

    folder.readable = true;
    shared.folders.fetch_add(1, Ordering::Relaxed);
    let mut excluded = 0;
    let mut direct_bytes = 0u64;
    let mut local_files = 0u64;
    let mut local_cats = [0u64; 6];
    let mut subdirs: Vec<PathBuf> = Vec::new();
    let mut files = Vec::new();

    while let Some(item) = timed_scan_step(profile, &mut times[SCAN_ENUMERATION], || entries.next())
    {
        if token.load(Ordering::Relaxed) {
            return folder;
        }
        let entry = match item {
            Ok(e) => e,
            Err(err) => {
                if !token.load(Ordering::Relaxed) {
                    let denied = err.kind() == std::io::ErrorKind::PermissionDenied;
                    shared.skipped_files.fetch_add(1, Ordering::Relaxed);
                    record_skipped_sample(shared, path, denied);
                    record_scan_issue(
                        shared,
                        if denied {
                            ScanIssue::Access
                        } else {
                            ScanIssue::Read
                        },
                        || path.to_path_buf(),
                    );
                }
                folder.incomplete = true;
                continue;
            }
        };
        let name = entry.file_name();
        let name_text = name.to_string_lossy();
        if !shared.budget.reserve(&name) {
            folder.incomplete = true;
            record_scan_issue(shared, ScanIssue::Budget, || path.to_path_buf());
            break;
        }
        if skip_scan_name(&name_text) {
            record_scan_issue(shared, ScanIssue::Policy, || path.join(&name));
            excluded += 1;
            continue;
        }

        // Windows DirEntry metadata is already carried by directory enumeration.
        let meta = match timed_scan_step(profile, &mut times[SCAN_METADATA], || entry.metadata()) {
            Ok(metadata) => metadata,
            Err(err) => {
                if !token.load(Ordering::Relaxed) {
                    let denied = err.kind() == std::io::ErrorKind::PermissionDenied;
                    if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                        shared.skipped_dirs.fetch_add(1, Ordering::Relaxed);
                    } else {
                        shared.skipped_files.fetch_add(1, Ordering::Relaxed);
                    }
                    record_skipped_sample(shared, &path.join(&name), denied);
                    record_scan_issue(
                        shared,
                        if denied {
                            ScanIssue::Access
                        } else {
                            ScanIssue::Metadata
                        },
                        || path.join(&name),
                    );
                }
                folder.incomplete = true;
                continue;
            }
        };
        #[cfg(windows)]
        let recall = {
            use std::os::windows::fs::MetadataExt;
            meta.file_attributes() & (0x1000 | 0x40000 | 0x400000) != 0
        };
        #[cfg(not(windows))]
        let recall = false;
        if meta.is_symlink() || metadata_is_reparse(&meta) || recall {
            record_scan_issue(
                shared,
                if recall {
                    ScanIssue::Cloud
                } else {
                    ScanIssue::Reparse
                },
                || path.join(&name),
            );
            excluded += 1;
            continue;
        }
        if meta.is_dir() {
            subdirs.push(path.join(&name));
            continue;
        }
        if !meta.is_file() {
            record_scan_issue(shared, ScanIssue::Policy, || path.join(&name));
            excluded += 1;
            continue;
        }
        let size = meta.len();
        timed_scan_step(profile, &mut times[SCAN_COUNT], || {
            local_files = local_files.saturating_add(1);
        });
        timed_scan_step(profile, &mut times[SCAN_AGGREGATION], || {
            direct_bytes = direct_bytes.saturating_add(size);
            let extension = Path::new(&name)
                .extension()
                .map(|value| value.to_string_lossy())
                .unwrap_or_default();
            let ext = if extension.bytes().any(|byte| byte.is_ascii_uppercase()) {
                std::borrow::Cow::Owned(extension.to_ascii_lowercase())
            } else {
                extension
            };
            let category = category_index(&ext);
            local_cats[category] = local_cats[category].saturating_add(size);

            let floor = shared.top_floor.load(Ordering::Relaxed);
            if size > 0 && (floor == 0 || size > floor) {
                push_top_file(
                    shared,
                    size,
                    path.join(&name).to_string_lossy().into_owned(),
                    name_text.into_owned(),
                    ext.into_owned(),
                );
            }
        });
        files.push(ScannedFile {
            name: name.into_boxed_os_str(),
            bytes: size,
            modified_ms: meta.modified().ok().map(unix_ms),
        });
    }

    if token.load(Ordering::Relaxed) {
        return folder;
    }

    drop(entries);
    folder.files = files.into_boxed_slice();
    folder.excluded_children = excluded != 0;
    shared.excluded.fetch_add(excluded, Ordering::Relaxed);
    shared.bytes.fetch_add(direct_bytes, Ordering::Relaxed);
    shared.files.fetch_add(local_files, Ordering::Relaxed);
    for (idx, bytes) in local_cats.iter().enumerate() {
        if *bytes > 0 {
            shared.cats[idx].fetch_add(*bytes, Ordering::Relaxed);
        }
    }

    let scan_child = |sub: PathBuf| {
        (!token.load(Ordering::Relaxed))
            .then(|| scan_worker_loop(&sub, depth + 1, pinned.as_ref(), shared, token))
    };
    let children: Vec<_> = if (depth < 4 && subdirs.len() > 1) || (depth < 12 && subdirs.len() >= 4)
    {
        subdirs.into_par_iter().filter_map(scan_child).collect()
    } else {
        subdirs.into_iter().map_while(scan_child).collect()
    };
    folder.folders = children.into_boxed_slice();
    if token.load(Ordering::Relaxed) {
        return folder;
    }
    let tree_start = profile.then(Instant::now);
    folder.bytes = direct_bytes;
    folder.file_count = local_files;
    for child in &folder.folders {
        folder.bytes = folder.bytes.saturating_add(child.bytes);
        folder.file_count = folder.file_count.saturating_add(child.file_count);
        folder.folder_count = folder.folder_count.saturating_add(child.folder_count + 1);
    }
    folder.empty_status = storage_intelligence::insights::indexed_empty(&folder);
    if let Some(start) = tree_start {
        times[SCAN_TREE] += start.elapsed().as_nanos() as u64;
        for (counter, elapsed) in shared.timings_ns.iter().zip(times) {
            counter.fetch_add(elapsed, Ordering::Relaxed);
        }
    }
    folder
}

#[tauri::command]
fn cancel_storage_scan(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    core: State<'_, aurora_core::CoreState>,
    scan_id: Option<u64>,
) -> Result<(), String> {
    if let Some(id) = scan_id
        && !state
            .storage_scanner
            .active_scan_snapshot()
            .is_some_and(|(active, _)| active == id)
    {
        return Ok(());
    }
    core.0
        .cancel_kind(CoreKind::StorageScan, &|| {
            let _ = app.emit("aurora-core:changed", ());
        })
        .map_err(|error| error.message)?;
    Ok(())
}

fn execute_drive_storage_scan(
    coordinator: Arc<StorageScanCoordinator>,
    path: String,
    profile: bool,
    job: &CoreTicket,
) -> Result<CoreDone<ScanResult>, CoreFailure> {
    let start = Instant::now();
    let started_ms = storage_index::unix_ms(std::time::SystemTime::now());
    let mut normalized = path.trim().to_string();
    if normalized.is_empty() {
        return Err(CoreError::invalid("storage", "Не указан путь для сканирования.").into());
    }
    if normalized.len() == 2 && normalized.ends_with(':') {
        normalized.push('\\');
    }

    let scan_guard = coordinator.begin_scan_with_token(normalized.clone(), job.token());
    let token = &scan_guard.cancel_token;
    let root_path = PathBuf::from(&normalized);
    #[cfg(windows)]
    let _root_pin = cleanup_fs::pin_directories(&root_path, true).map_err(|err| {
        CoreFailure::legacy(
            CoreError::io("storage", &err),
            format!(
                "Не удалось безопасно открыть каталог {}: {}",
                normalized, err
            ),
        )
    })?;
    std::fs::read_dir(&root_path).map_err(|err| {
        CoreFailure::legacy(
            CoreError::io("storage", &err),
            format!("Не удалось открыть каталог {}: {}", normalized, err),
        )
    })?;
    job.progress("Сканирование файлов", None);

    let shared = ScanShared {
        budget: IndexBudget::default(),
        folders: AtomicU64::new(0),
        excluded: AtomicU64::new(0),
        profiling: profile,
        timings_ns: std::array::from_fn(|_| AtomicU64::new(0)),
        files: AtomicU64::new(0),
        bytes: AtomicU64::new(0),
        cats: std::array::from_fn(|_| AtomicU64::new(0)),
        top: Mutex::new(BinaryHeap::new()),
        top_floor: AtomicU64::new(0),
        skipped_dirs: AtomicU64::new(0),
        access_denied_dirs: AtomicU64::new(0),
        skipped_files: AtomicU64::new(0),
        skipped_samples: Mutex::new(Vec::new()),
        issues: std::array::from_fn(|_| AtomicU64::new(0)),
        issue_samples: std::array::from_fn(|_| Mutex::new(Vec::new())),
    };
    let indexed_root = scan_worker_loop(&root_path, 0, None, &shared, token);

    if token.load(Ordering::Relaxed) {
        return Err(CoreFailure::legacy(
            CoreError::cancelled("storage"),
            "SCAN_CANCELLED".into(),
        ));
    }

    let finalize_start = Instant::now();
    let total_scanned_bytes = shared.bytes.load(Ordering::Relaxed);
    let total_files_count = shared.files.load(Ordering::Relaxed);
    let skipped_dirs_count = shared.skipped_dirs.load(Ordering::Relaxed);
    let access_denied_count = shared.access_denied_dirs.load(Ordering::Relaxed);
    let skipped_files_count = shared.skipped_files.load(Ordering::Relaxed);
    let budget_hit =
        shared.issues[storage_index::ScanIssue::Budget as usize].load(Ordering::Relaxed) > 0;
    let is_partial =
        skipped_dirs_count > 0 || access_denied_count > 0 || skipped_files_count > 0 || budget_hit;
    let skipped_samples = shared
        .skipped_samples
        .lock()
        .map(|s| s.clone())
        .unwrap_or_default();

    let top_heap = shared
        .top
        .lock()
        .map(|mut heap| std::mem::take(&mut *heap))
        .unwrap_or_default();

    let mut top_files: Vec<FileEntry> = top_heap
        .into_iter()
        .map(|Reverse((size_bytes, path, name, extension))| {
            let app_label = content_label(&path);
            FileEntry {
                path,
                name,
                size_bytes,
                extension,
                app_label,
            }
        })
        .collect();
    top_files.sort_by(|a, b| b.size_bytes.cmp(&a.size_bytes));

    let root_name = root_path
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| normalized.clone());

    let root_node = FolderNode {
        name: root_name,
        path: normalized.clone(),
        size_bytes: total_scanned_bytes,
        children: Vec::new(),
    };

    let category_sizes = vec![
        (
            "Игры и софт".to_string(),
            shared.cats[1].load(Ordering::Relaxed),
        ),
        ("Видео".to_string(), shared.cats[0].load(Ordering::Relaxed)),
        (
            "Архивы и образы".to_string(),
            shared.cats[2].load(Ordering::Relaxed),
        ),
        ("Аудио".to_string(), shared.cats[3].load(Ordering::Relaxed)),
        (
            "Документы".to_string(),
            shared.cats[4].load(Ordering::Relaxed),
        ),
        ("Прочее".to_string(), shared.cats[5].load(Ordering::Relaxed)),
    ];

    let mut result = ScanResult {
        target_path: normalized,
        total_scanned_bytes,
        total_files_count,
        root_node,
        top_files,
        category_sizes,
        scan_id: scan_guard.scan_id,
        skipped_dirs_count,
        access_denied_count,
        skipped_files_count,
        is_partial,
        skipped_samples,
        total_dirs_count: shared.folders.load(Ordering::Relaxed),
        excluded_count: shared.excluded.load(Ordering::Relaxed),
        diagnostics: None,
    };
    if profile {
        let finalize_ms = finalize_start.elapsed().as_secs_f64() * 1000.0;
        let serialization_start = Instant::now();
        let json_bytes = serde_json::to_vec(&result)
            .map_err(|_| {
                CoreError::new(
                    "scan_serialization",
                    CoreCategory::InternalError,
                    "storage",
                    "Не удалось сформировать снимок.",
                )
            })?
            .len();
        let serialization_sample_ms = serialization_start.elapsed().as_secs_f64() * 1000.0;
        let ms = |index: usize| shared.timings_ns[index].load(Ordering::Relaxed) as f64 / 1e6;
        result.diagnostics = Some(StorageScanDiagnostics {
            elapsed_ms: start.elapsed().as_secs_f64() * 1000.0,
            enumeration_worker_ms: ms(SCAN_ENUMERATION),
            metadata_worker_ms: ms(SCAN_METADATA),
            counting_worker_ms: ms(SCAN_COUNT),
            aggregation_worker_ms: ms(SCAN_AGGREGATION),
            tree_worker_ms: ms(SCAN_TREE),
            finalize_ms,
            serialization_sample_ms,
            json_bytes,
        });
    }
    job.freeze("Публикация индекса")
        .map_err(|err| CoreFailure::legacy(err, "SCAN_CANCELLED".into()))?;
    let coverage = storage_index::Coverage {
        start_ms: started_ms,
        end_ms: storage_index::unix_ms(std::time::SystemTime::now()),
        elapsed_ms: start.elapsed().as_millis() as u64,
        dirs: result.total_dirs_count,
        counts: std::array::from_fn(|i| shared.issues[i].load(Ordering::Relaxed)),
        samples: shared
            .issue_samples
            .into_iter()
            .zip(storage_index::ScanIssue::ALL)
            .flat_map(|(sample, reason)| {
                sample
                    .into_inner()
                    .unwrap_or_default()
                    .into_iter()
                    .map(move |path| (path, reason))
            })
            .collect(),
    };
    coordinator
        .store_index(
            scan_guard.scan_id,
            storage_index::StorageIndex {
                path: root_path,
                root: indexed_root,
                is_partial,
                coverage,
                largest: Default::default(),
                page_revision: Default::default(),
                empty_checks: Default::default(),
            },
        )
        .map_err(|message| {
            let error = if message == "SCAN_CANCELLED" {
                CoreError::cancelled("storage")
            } else {
                CoreError::new(
                    "index_failed",
                    CoreCategory::InternalError,
                    "storage",
                    "Не удалось сохранить индекс.",
                )
            };
            CoreFailure::legacy(error, message)
        })?;
    let errors = skipped_dirs_count.saturating_add(skipped_files_count);
    let mut done = CoreDone::new(
        result,
        CoreOutcome::counts(
            "Снимок накопителя готов.",
            total_files_count,
            errors,
            Some(total_scanned_bytes),
        ),
    );
    if is_partial {
        done.warnings.push(
            if budget_hit {
                "Достигнут предел индекса. Сводка включает обследованные объекты."
            } else {
                "Часть файлов или папок пропущена."
            }
            .into(),
        );
    }
    Ok(done)
}

#[tauri::command]
async fn scan_storage(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    core: State<'_, aurora_core::CoreState>,
    path: String,
    profile: Option<bool>,
) -> Result<ScanResult, String> {
    let coordinator = Arc::clone(&state.storage_scanner);
    aurora_core::run(
        app,
        core.0.clone(),
        CoreKind::StorageScan,
        true,
        move |job| execute_drive_storage_scan(coordinator, path, profile.unwrap_or(false), job),
    )
    .await
    .map_err(|failure| {
        if failure.error.category == CoreCategory::Cancelled {
            "SCAN_CANCELLED".into()
        } else {
            failure.old_message()
        }
    })
}

#[tauri::command]
async fn scan_drive_storage(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    core: State<'_, aurora_core::CoreState>,
    path: String,
    profile: Option<bool>,
) -> Result<ScanResult, String> {
    scan_storage(app, state, core, path, profile).await
}

#[tauri::command]
async fn locate_storage_file(
    state: State<'_, AppState>,
    scan_id: u64,
    path: String,
) -> Result<(String, String), String> {
    let index = state.storage_scanner.index(scan_id)?;
    tauri::async_runtime::spawn_blocking(move || {
        index
            .locate_file(Path::new(&path))
            .ok_or_else(|| "Файл отсутствует в снимке".to_owned())
    })
    .await
    .map_err(|err| format!("Не удалось прочитать индекс: {err}"))?
}

#[tauri::command]
async fn get_storage_directory(
    state: State<'_, AppState>,
    scan_id: u64,
    folder: String,
    offset: usize,
    sort: storage_index::SortBy,
    descending: bool,
) -> Result<storage_index::DirectoryPage, String> {
    let index = state.storage_scanner.index(scan_id)?;
    tauri::async_runtime::spawn_blocking(move || index.page(&folder, offset, sort, descending))
        .await
        .map_err(|err| format!("Не удалось прочитать индекс: {err}"))?
}

#[derive(Clone, Serialize)]
struct ExternalRtt {
    timestamp_ms: u64,
    host: Ipv4Addr,
    method: &'static str,
    route: Option<String>,
    rtt_ms: Option<u32>,
}

pub(crate) fn compute_throughput_kbps(
    delta_rx_bytes: u64,
    delta_tx_bytes: u64,
    elapsed: Duration,
) -> (f32, f32) {
    let dt_secs = elapsed.as_secs_f32();
    if dt_secs <= 0.01 {
        return (0.0, 0.0);
    }
    (
        (delta_rx_bytes as f32 / 1024.0) / dt_secs,
        (delta_tx_bytes as f32 / 1024.0) / dt_secs,
    )
}

#[tauri::command]
async fn get_system_metrics(state: State<'_, AppState>) -> Result<SystemMetrics, String> {
    let (cpu_usage, ram_used, ram_total, ram_percentage, swap_used_gb, swap_total_gb) = {
        let mut sys = state
            .sys
            .lock()
            .map_err(|_| "Системный монитор заблокирован".to_string())?;

        sys.refresh_cpu_usage();
        sys.refresh_memory();

        let cpu_usage = cpu_load_reading(sys.cpus().len(), sys.global_cpu_usage());
        let ram_used = sys.used_memory() as f32 / 1024.0 / 1024.0 / 1024.0;
        let ram_total = sys.total_memory() as f32 / 1024.0 / 1024.0 / 1024.0;
        let ram_percentage = if ram_total > 0.0 {
            (ram_used / ram_total) * 100.0
        } else {
            0.0
        };

        let swap_used_gb = sys.used_swap() as f32 / 1024.0 / 1024.0 / 1024.0;
        let swap_total_gb = sys.total_swap() as f32 / 1024.0 / 1024.0 / 1024.0;
        (
            cpu_usage,
            ram_used,
            ram_total,
            ram_percentage,
            swap_used_gb,
            swap_total_gb,
        )
    };

    let (net_rx_kbps, net_tx_kbps) = if let Some(rates) = state
        .net_monitor
        .lock()
        .ok()
        .and_then(|mut nm| nm.read_system_throughput_kbps().ok())
    {
        rates
    } else if let Ok(mut networks) = state.networks.lock() {
        let now = Instant::now();
        let prev_at = state
            .networks_last_refresh
            .lock()
            .ok()
            .and_then(|mut slot| slot.replace(now));
        networks.refresh(true);
        let mut total_rx_bytes: u64 = 0;
        let mut total_tx_bytes: u64 = 0;

        for (_interface_name, data) in networks.iter() {
            total_rx_bytes = total_rx_bytes.saturating_add(data.received());
            total_tx_bytes = total_tx_bytes.saturating_add(data.transmitted());
        }

        if let Some(prev) = prev_at {
            compute_throughput_kbps(
                total_rx_bytes,
                total_tx_bytes,
                now.saturating_duration_since(prev),
            )
        } else {
            (0.0, 0.0)
        }
    } else {
        (0.0, 0.0)
    };

    let net_ping_sample = None;
    let net_ping_ms = None;
    let net_ping_method = "";
    update_tray_ping(&state, net_ping_ms, net_ping_method);

    let (mut disk_free_gb, mut disk_total_gb) =
        state.disk_space.lock().map(|slot| *slot).unwrap_or((0, 0));
    if disk_total_gb == 0 {
        let disks = Disks::new_with_refreshed_list();
        let sample = system_drive_space_gb(&disks);
        disk_free_gb = sample.0;
        disk_total_gb = sample.1;
        if let Ok(mut slot) = state.disk_space.lock() {
            *slot = sample;
        }
    }
    settings::consider_disk(disk_free_gb, disk_total_gb);

    Ok(SystemMetrics {
        cpu_usage,
        ram_used_gb: ram_used,
        ram_total_gb: ram_total,
        ram_percentage,
        swap_used_gb,
        swap_total_gb,
        disk_free_gb,
        disk_total_gb,
        net_rx_kbps,
        net_tx_kbps,
        net_ping_ms,
        net_ping_method: net_ping_method.to_owned(),
        net_ping_sample,
    })
}

#[tauri::command]
fn get_power_timer_state(
    state: State<'_, AppState>,
) -> Result<Option<power_manager::PowerTimerState>, String> {
    state.power_timer.get_state()
}

#[tauri::command]
async fn schedule_power_timer(
    state: State<'_, AppState>,
    seconds: u64,
    action: String,
) -> Result<power_manager::PowerTimerState, String> {
    let parsed_action = power_manager::PowerTimerAction::parse(&action)?;
    let power_timer = Arc::clone(&state.power_timer);
    tauri::async_runtime::spawn_blocking(move || power_timer.schedule_timer(seconds, parsed_action))
        .await
        .map_err(|e| format!("Ошибка потока планировщика питания: {e}"))?
}

#[tauri::command]
async fn cancel_power_timer(state: State<'_, AppState>) -> Result<(), String> {
    let power_timer = Arc::clone(&state.power_timer);
    tauri::async_runtime::spawn_blocking(move || power_timer.cancel_timer())
        .await
        .map_err(|e| format!("Ошибка потока отмены таймера питания: {e}"))?
}

#[tauri::command]
async fn schedule_shutdown(
    state: State<'_, AppState>,
    seconds: u64,
    restart: bool,
) -> Result<power_manager::PowerTimerState, String> {
    let action = if restart {
        power_manager::PowerTimerAction::Restart
    } else {
        power_manager::PowerTimerAction::Shutdown
    };
    let power_timer = Arc::clone(&state.power_timer);
    tauri::async_runtime::spawn_blocking(move || power_timer.schedule_timer(seconds, action))
        .await
        .map_err(|e| format!("Ошибка потока планировщика выключения: {e}"))?
}

#[tauri::command]
async fn system_power_action(state: State<'_, AppState>, action: String) -> Result<(), String> {
    let power_timer = Arc::clone(&state.power_timer);
    tauri::async_runtime::spawn_blocking(move || power_timer.execute_immediate_action(&action))
        .await
        .map_err(|e| format!("Ошибка потока действия питания: {e}"))?
}

#[tauri::command]
async fn cancel_shutdown(state: State<'_, AppState>) -> Result<(), String> {
    let power_timer = Arc::clone(&state.power_timer);
    tauri::async_runtime::spawn_blocking(move || power_timer.cancel_timer())
        .await
        .map_err(|e| format!("Ошибка потока отмены выключения: {e}"))?
}

// Проверка повышения прав по токену текущего процесса.
pub(crate) fn check_is_elevated_admin() -> bool {
    #[cfg(target_os = "windows")]
    {
        windows_host::token_is_elevated()
    }
    #[cfg(not(target_os = "windows"))]
    {
        false
    }
}

#[tauri::command]
fn is_elevated_admin() -> bool {
    check_is_elevated_admin()
}

#[tauri::command]
fn restart_as_admin() -> Result<(), String> {
    Err("Повышенный запуск AURORA недоступен: для этой поставки не подтверждены подписи и защита каталога приложения и компонентов датчиков.".into())
}

fn allow_hwmon_token(elevation: Result<bool, &'static str>) -> Result<(), &'static str> {
    match elevation {
        Ok(false) => Ok(()),
        Ok(true) => Err(
            "Служба датчиков запускается только с обычными правами: доверие к повышенному комплекту не подтверждено.",
        ),
        Err(error) => Err(error),
    }
}

#[cfg(all(test, windows))]
#[test]
fn hwmon_denies_elevated_and_unknown_tokens() {
    assert!(allow_hwmon_token(Ok(false)).is_ok());
    assert!(allow_hwmon_token(Ok(true)).is_err());
    assert!(allow_hwmon_token(Err("unknown")).is_err());
    assert!(restart_as_admin().is_err());
}

fn cleanup_app_resources(app: &tauri::AppHandle) {
    if let Some(core) = app.try_state::<aurora_core::CoreState>() {
        core.0.shutdown();
    }
    #[cfg(windows)]
    if let Ok(mut leases) = PROCESS_SUSPENSIONS.lock() {
        leases.clear();
    }

    archive::cancel_active_archive();
    if let Some(state) = app.try_state::<AppState>() {
        let _ = state.storage_scanner.cancel_scan(None);
        let _ = state.drop_hub.stop();
        state.drop_hub.wait_until_stopped();
        if let Ok(mut wd) = state.hwmon_watchdog.lock() {
            wd.shutdown_requested = true;
        }
        terminate_sidecar_child(&state.hw_sidecar_child);
    }
}

#[tauri::command]
fn app_exit(app: tauri::AppHandle) {
    cleanup_app_resources(&app);
    app.exit(0);
}

#[tauri::command]
fn hide_to_tray(app: tauri::AppHandle) {
    if let Some(hud) = app.get_webview_window("tray_hud") {
        let _ = set_tray_hud_visibility(&hud, false);
    }
    if let Some(window) = app.get_webview_window("main") {
        if window.hide().is_ok() {
            let _ = window.emit_to("main", "aurora-window-visibility", false);
        }
    }
}

#[tauri::command]
fn restore_from_tray(app: tauri::AppHandle) {
    reveal_main_window(&app);
}

#[tauri::command]
fn hide_tray_hud(app: tauri::AppHandle) -> Result<(), String> {
    let hud = app
        .get_webview_window("tray_hud")
        .ok_or_else(|| "Окно трея недоступно".to_string())?;
    set_tray_hud_visibility(&hud, false).map_err(|error| error.to_string())
}

fn set_tray_hud_visibility(hud: &tauri::WebviewWindow, visible: bool) -> tauri::Result<()> {
    if visible {
        hud.show()?;
    } else {
        hud.hide()?;
    }
    let _ = hud.emit_to("tray_hud", "aurora-tray-hud-visibility", visible);
    Ok(())
}

fn flush_dns_cache() -> Result<(), String> {
    let mut cmd = crate::windows_host::system_command("ipconfig");
    cmd.args(["/flushdns"]);
    #[cfg(target_os = "windows")]
    cmd.creation_flags(CREATE_NO_WINDOW);
    let output = cmd
        .output()
        .map_err(|e| format!("Не удалось запустить ipconfig /flushdns: {}", e))?;
    if output.status.success() {
        Ok(())
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        Err(if stderr.is_empty() {
            "Очистка кэша DNS не выполнена".to_string()
        } else {
            stderr
        })
    }
}

#[tauri::command]
async fn flush_dns() -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(flush_dns_cache)
        .await
        .map_err(|err| format!("Ошибка потока очистки кэша DNS: {err}"))?
}

#[derive(Serialize, Clone)]
struct RouteProbe {
    label: String,
    host: String,
    #[serde(flatten)]
    measurement: RouteMeasurement,
    observed_at: u64,
}

#[derive(Clone, Serialize)]
struct RouteMeasurement {
    ping_ms: Option<u32>,
    rtt_range_ms: Option<u32>,
    method: &'static str,
    outcome: &'static str,
    responses: usize,
    attempts: usize,
}

fn sample_route(
    active: impl Fn() -> bool,
    mut icmp: impl FnMut() -> Result<u32, &'static str>,
    mut tcp: impl FnMut() -> Result<u32, &'static str>,
) -> RouteMeasurement {
    let mut last = RouteMeasurement {
        ping_ms: None,
        rtt_range_ms: None,
        method: "ICMP",
        outcome: "unavailable",
        responses: 0,
        attempts: 0,
    };
    for (method, probe) in [
        (
            "ICMP",
            &mut icmp as &mut dyn FnMut() -> Result<u32, &'static str>,
        ),
        (
            "TCP",
            &mut tcp as &mut dyn FnMut() -> Result<u32, &'static str>,
        ),
    ] {
        let mut samples = Vec::new();
        let mut attempts = 0;
        let mut outcome = "unavailable";
        while attempts < 3 {
            if !active() {
                outcome = "cancelled";
                break;
            }
            attempts += 1;
            match probe() {
                Ok(value) => samples.push(value),
                Err(reason) => {
                    outcome = reason;
                    if method == "ICMP" && samples.is_empty() {
                        break;
                    }
                }
            }
        }
        let fastest = samples.iter().copied().min();
        last = RouteMeasurement {
            ping_ms: fastest,
            rtt_range_ms: fastest
                .zip(samples.iter().copied().max())
                .filter(|_| samples.len() > 1)
                .map(|(min, max)| max - min),
            method,
            responses: samples.len(),
            attempts,
            outcome: if outcome == "cancelled" {
                outcome
            } else if samples.len() == 3 {
                "reply"
            } else if !samples.is_empty() {
                "partial"
            } else {
                outcome
            },
        };
        if last.ping_ms.is_some() || last.outcome == "cancelled" {
            break;
        }
    }
    last
}

fn measure_route(ip: Ipv4Addr, port: u16, active: impl Fn() -> bool) -> RouteMeasurement {
    let addr = SocketAddr::new(IpAddr::V4(ip), port);
    sample_route(
        active,
        || net_monitor::diagnostic_ping(addr, 500),
        || {
            let started = Instant::now();
            TcpStream::connect_timeout(&addr, Duration::from_millis(700))
                .map(|_| started.elapsed().as_millis() as u32)
                .map_err(|error| match error.kind() {
                    std::io::ErrorKind::TimedOut => "timeout",
                    std::io::ErrorKind::ConnectionRefused => "connection_refused",
                    _ => "connection_error",
                })
        },
    )
}

#[derive(Default)]
struct RouteProbeGate {
    epoch: u64,
    enabled: bool,
    pending: bool,
    last_started: Option<Instant>,
}
impl RouteProbeGate {
    fn request(&mut self, enable: bool, now: Instant) -> Option<u64> {
        if !enable {
            self.enabled = false;
            self.epoch = self.epoch.wrapping_add(1);
            return None;
        }
        self.enabled = true;
        if self.pending
            || self
                .last_started
                .is_some_and(|last| now.saturating_duration_since(last) < Duration::from_secs(5))
        {
            return None;
        }
        self.pending = true;
        self.last_started = Some(now);
        Some(self.epoch)
    }
}

static ROUTE_PROBE: std::sync::LazyLock<Mutex<RouteProbeGate>> =
    std::sync::LazyLock::new(|| Mutex::new(RouteProbeGate::default()));

fn route_probe_active(epoch: u64) -> bool {
    ROUTE_PROBE
        .lock()
        .is_ok_and(|state| state.enabled && state.epoch == epoch)
}

#[tauri::command]
async fn probe_game_routes(enable: bool) -> Result<Option<Vec<RouteProbe>>, String> {
    let epoch = ROUTE_PROBE
        .lock()
        .map_err(|_| "Проба маршрутов недоступна")?
        .request(enable, Instant::now());
    let Some(epoch) = epoch else {
        return Ok(None);
    };
    let result = tauri::async_runtime::spawn_blocking(move || {
        let targets = [
            ("DNS / Магистраль", Ipv4Addr::new(1, 1, 1, 1), 53u16),
            ("СНГ / Москва", Ipv4Addr::new(162, 159, 135, 234), 443u16),
            ("Европа / Cloudflare", Ipv4Addr::new(1, 0, 0, 1), 53u16),
        ];
        let mut measured = Vec::new();
        for (label, ip, port) in targets {
            if !route_probe_active(epoch) {
                break;
            }
            let measurement = measure_route(ip, port, || route_probe_active(epoch));
            measured.push(RouteProbe {
                label: label.into(),
                host: ip.to_string(),
                measurement,
                observed_at: aurora_core::contracts::now(),
            });
        }
        measured
    })
    .await;
    let mut state = ROUTE_PROBE
        .lock()
        .map_err(|_| "Проба маршрутов недоступна")?;
    state.pending = false;
    let still_enabled = state.enabled && state.epoch == epoch;
    result
        .map(|rows| still_enabled.then_some(rows))
        .map_err(|err| format!("Проверка маршрутов не завершена: {err}"))
}

#[test]
fn route_sampling_preserves_zero_and_keeps_failed_methods_separate() {
    let mut icmp = [Ok(0), Err("timeout"), Ok(4)].into_iter();
    let good = sample_route(
        || true,
        || icmp.next().unwrap(),
        || panic!("ICMP already replied"),
    );
    assert_eq!(
        (
            good.ping_ms,
            good.rtt_range_ms,
            good.attempts,
            good.responses,
            good.method,
            good.outcome
        ),
        (Some(0), Some(4), 3, 2, "ICMP", "partial")
    );
    let failed = sample_route(|| true, || Err("unavailable"), || Err("connection_refused"));
    assert_eq!(
        (failed.ping_ms, failed.outcome, failed.responses),
        (None, "connection_refused", 0)
    );
    let cancelled = sample_route(|| false, || panic!(), || panic!());
    assert_eq!(
        (cancelled.ping_ms, cancelled.outcome, cancelled.attempts),
        (None, "cancelled", 0)
    );
}

#[test]
fn route_probe_consent_and_rate_limit_gate_mock_transport() {
    let now = Instant::now();
    let mut gate = RouteProbeGate::default();
    let mut calls = 0;
    assert!(!gate.enabled);
    if gate.request(false, now).is_some() {
        calls += 1;
    }
    assert_eq!(calls, 0);
    let first = gate.request(true, now).unwrap();
    calls += 1;
    assert!(gate.request(true, now).is_none());
    assert!(gate.request(false, now).is_none());
    assert!(!gate.enabled && first != gate.epoch);
    gate.pending = false;
    assert!(gate.request(true, now + Duration::from_secs(4)).is_none());
    if gate.request(true, now + Duration::from_secs(5)).is_some() {
        calls += 1;
    }
    assert_eq!(calls, 2);
}

#[derive(Serialize, Clone)]
struct DiskHealthInfo {
    device_id: Option<u32>,
    serial_number: String,
    model: String,
    kind: String,
    firmware: String,
    health_percent: Option<u32>,
    health_label: String,
    available_spare: Option<u32>,
    power_on_hours: Option<u64>,
    power_cycles: Option<u64>,
    temp_c: Option<u32>,
    tbw_tb: Option<f64>,
    read_tb: Option<f64>,
}

#[derive(Deserialize)]
struct RawDiskHealth {
    device_id: Option<serde_json::Value>,
    serial_number: Option<String>,
    model: Option<String>,
    media: Option<String>,
    bus: Option<String>,
    health: Option<String>,
    temp_c: Option<f64>,
    power_on_hours: Option<f64>,
    power_cycles: Option<f64>,
    wear: Option<f64>,
    bytes_written: Option<f64>,
    bytes_read: Option<f64>,
}

fn parse_json_u32(val: Option<serde_json::Value>) -> Option<u32> {
    match val? {
        serde_json::Value::Number(n) => n.as_u64().and_then(|v| u32::try_from(v).ok()),
        serde_json::Value::String(s) => s.trim().parse::<u32>().ok(),
        _ => None,
    }
}

fn query_powershell_disk_fallback() -> Result<Vec<storage_smart::FallbackDiskRecord>, String> {
    let script = r#"
$ErrorActionPreference='SilentlyContinue'
$rows = New-Object System.Collections.Generic.List[object]
Get-PhysicalDisk | ForEach-Object {
  $rel = $_ | Get-StorageReliabilityCounter
  $written = $null
  $read = $null
  $cycles = $null
  if ($null -ne $rel) {
    foreach ($name in @('WriteBytesTotal','HostBytesWritten','NandBytesWritten')) {
      $prop = $rel.PSObject.Properties[$name]
      if ($null -ne $prop -and $null -ne $prop.Value) {
        $number = 0.0
        if ([double]::TryParse([string]$prop.Value, [ref]$number) -and $number -gt 0) { $written = $number; break }
      }
    }
    foreach ($name in @('ReadBytesTotal','HostBytesRead')) {
      $prop = $rel.PSObject.Properties[$name]
      if ($null -ne $prop -and $null -ne $prop.Value) {
        $number = 0.0
        if ([double]::TryParse([string]$prop.Value, [ref]$number) -and $number -gt 0) { $read = $number; break }
      }
    }
    $cyclesProp = $rel.PSObject.Properties['StartStopCycles']
    if ($null -ne $cyclesProp -and $null -ne $cyclesProp.Value) {
      $cnum = 0.0
      if ([double]::TryParse([string]$cyclesProp.Value, [ref]$cnum) -and $cnum -ge 0) { $cycles = $cnum }
    }
  }
  $rows.Add([pscustomobject]@{
    device_id = [string]$_.DeviceId
    serial_number = [string]$_.SerialNumber
    model = [string]$_.FriendlyName
    media = [string]$_.MediaType
    bus = [string]$_.BusType
    health = [string]$_.HealthStatus
    temp_c = if ($null -ne $rel) { $rel.Temperature } else { $null }
    power_on_hours = if ($null -ne $rel) { $rel.PowerOnHours } else { $null }
    power_cycles = $cycles
    wear = if ($null -ne $rel) { $rel.Wear } else { $null }
    bytes_written = $written
    bytes_read = $read
  }) | Out-Null
}
ConvertTo-Json -InputObject @($rows.ToArray()) -Compress
"#;
    let mut cmd = crate::windows_host::system_command("powershell.exe");
    cmd.args(["-NoProfile", "-NonInteractive", "-Command", script]);
    #[cfg(target_os = "windows")]
    cmd.creation_flags(CREATE_NO_WINDOW);
    let output = cmd
        .output()
        .map_err(|err| format!("Не удалось опросить накопители: {err}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(if stderr.trim().is_empty() {
            "Windows не вернула сведения S.M.A.R.T.".to_string()
        } else {
            stderr.trim().to_string()
        });
    }
    let raw = String::from_utf8_lossy(&output.stdout);
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed == "null" {
        return Ok(Vec::new());
    }
    let rows: Vec<RawDiskHealth> = serde_json::from_str(trimmed)
        .or_else(|_| serde_json::from_str::<RawDiskHealth>(trimmed).map(|row| vec![row]))
        .map_err(|err| format!("Не удалось разобрать ответ накопителей: {err}"))?;

    Ok(rows
        .into_iter()
        .map(|row| storage_smart::FallbackDiskRecord {
            device_id: parse_json_u32(row.device_id),
            serial_number: row.serial_number.unwrap_or_default().trim().to_string(),
            model: row.model.unwrap_or_default().trim().to_string(),
            media: row.media.unwrap_or_default(),
            bus: row.bus.unwrap_or_default(),
            health_status: row.health.unwrap_or_default(),
            temp_c: row
                .temp_c
                .filter(|v| v.is_finite() && *v > 0.0 && *v < 120.0)
                .map(|v| v.round() as u32),
            power_on_hours: row
                .power_on_hours
                .filter(|v| v.is_finite() && *v >= 0.0)
                .map(|v| v.round() as u64),
            power_cycles: row
                .power_cycles
                .filter(|v| v.is_finite() && *v >= 0.0)
                .map(|v| v.round() as u64),
            wear: row
                .wear
                .filter(|v| v.is_finite() && *v >= 0.0 && *v <= 100.0),
            bytes_written: row
                .bytes_written
                .filter(|v| v.is_finite() && *v > 0.0)
                .map(|v| v.round() as u64),
            bytes_read: row
                .bytes_read
                .filter(|v| v.is_finite() && *v > 0.0)
                .map(|v| v.round() as u64),
        })
        .collect())
}

fn to_disk_health_info(d: storage_smart::SmartDiskMetrics) -> DiskHealthInfo {
    DiskHealthInfo {
        device_id: d.device_id,
        serial_number: d.serial_number,
        model: d.model,
        kind: d.kind,
        firmware: d.firmware,
        health_percent: d.health_percent,
        health_label: d.health_label,
        available_spare: d.available_spare,
        power_on_hours: d.power_on_hours,
        power_cycles: d.power_cycles,
        temp_c: d.temp_c,
        tbw_tb: d.tbw_tb,
        read_tb: d.read_tb,
    }
}

#[tauri::command]
async fn get_disk_health_info() -> Result<Vec<DiskHealthInfo>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        // Сначала пробуем прямой нативный Win32 IOCTL_STORAGE_QUERY_PROPERTY (работает без Администратора и без PowerShell).
        let native_disks = storage_smart::query_physical_disks_smart();
        let needs_fallback = native_disks.is_empty()
            || native_disks
                .iter()
                .any(|d| !storage_smart::has_usable_native_smart(d));

        let final_disks = if needs_fallback {
            match query_powershell_disk_fallback() {
                Ok(fallback_rows) => {
                    storage_smart::merge_native_and_fallback_disks(native_disks, fallback_rows)
                }
                Err(err) => {
                    if native_disks.is_empty() {
                        return Err(err);
                    }
                    native_disks
                }
            }
        } else {
            native_disks
        };

        Ok(final_disks.into_iter().map(to_disk_health_info).collect())
    })
    .await
    .map_err(|e| format!("Ошибка потока опроса SMART: {e}"))?
}

#[derive(Serialize, Clone)]
struct StabilityReport {
    sent: u32,
    received: u32,
    loss_percent: f32,
    min_ms: Option<u32>,
    avg_ms: Option<f32>,
    max_ms: Option<u32>,
    jitter_ms: Option<f32>,
}

fn summarize_stability(samples: &[u32], sent: u32) -> StabilityReport {
    let received = samples.len() as u32;
    let avg_ms = (!samples.is_empty())
        .then(|| samples.iter().map(|&value| value as f32).sum::<f32>() / received as f32);
    let jitter_ms = avg_ms.filter(|_| received > 1).map(|avg| {
        let variance = samples
            .iter()
            .map(|&value| (value as f32 - avg).powi(2))
            .sum::<f32>()
            / received as f32;
        variance.sqrt()
    });
    StabilityReport {
        sent,
        received,
        loss_percent: ((sent - received) as f32 / sent as f32) * 100.0,
        min_ms: samples.iter().min().copied(),
        avg_ms,
        max_ms: samples.iter().max().copied(),
        jitter_ms,
    }
}

static STABILITY_DONE: AtomicU32 = AtomicU32::new(0);

fn allowed_probe_host(host: &str) -> bool {
    matches!(host, "162.159.135.234" | "1.0.0.1" | "1.1.1.1")
}

fn parse_ping_ms(stdout: &[u8]) -> Option<u32> {
    let lower: Vec<u8> = stdout
        .iter()
        .map(|byte| byte.to_ascii_lowercase())
        .collect();
    let ttl = lower.windows(4).position(|window| window == b"ttl=")?;
    if let Some(pos) = lower.windows(5).position(|window| window == b"time=") {
        return Some(read_leading_u32(&lower[pos + 5..]).unwrap_or(1));
    }
    if lower.windows(5).any(|window| window == b"time<") {
        return Some(1);
    }
    let head = &lower[..ttl];
    let eq = head.iter().rposition(|byte| *byte == b'=')?;
    read_leading_u32(&head[eq + 1..])
}

fn read_leading_u32(bytes: &[u8]) -> Option<u32> {
    let digits: String = bytes
        .iter()
        .copied()
        .take_while(|byte| byte.is_ascii_digit())
        .map(char::from)
        .collect();
    if digits.is_empty() {
        None
    } else {
        digits.parse().ok()
    }
}

fn ping_once(host: &str) -> Option<u32> {
    if let Ok(ip) = host.parse::<Ipv4Addr>() {
        return net_monitor::icmp_ping_ipv4(ip, 1000).map(|ms| ms.max(1));
    }
    let mut cmd = crate::windows_host::system_command("ping");
    cmd.args(["-4", "-n", "1", "-w", "1000", host]);
    #[cfg(target_os = "windows")]
    cmd.creation_flags(CREATE_NO_WINDOW);
    let output = cmd.output().ok()?;
    parse_ping_ms(&output.stdout)
}

#[tauri::command]
async fn get_network_telemetry(
    state: State<'_, AppState>,
    selected_adapter_id: Option<String>,
    reset_session: Option<bool>,
) -> Result<net_monitor::NetworkTelemetrySnapshot, String> {
    let monitor = Arc::clone(&state.net_monitor);
    tauri::async_runtime::spawn_blocking(move || {
        monitor
            .lock()
            .map_err(|_| "Монитор сетевых интерфейсов заблокирован".to_string())?
            .snapshot(
                selected_adapter_id.as_deref(),
                reset_session.unwrap_or(false),
            )
    })
    .await
    .map_err(|e| format!("Ошибка потока опроса сетевых интерфейсов: {e}"))?
}

#[tauri::command]
async fn probe_network_health(
    gateway_ip: Option<String>,
    external_host: Option<String>,
) -> Result<net_monitor::NetworkHealthProbe, String> {
    tauri::async_runtime::spawn_blocking(move || {
        net_monitor::probe_network_health(gateway_ip, external_host)
    })
    .await
    .map_err(|e| format!("Ошибка потока диагностики сети: {e}"))
}

#[tauri::command]
fn get_stability_progress() -> u32 {
    STABILITY_DONE.load(Ordering::Relaxed)
}

#[tauri::command]
async fn run_stability_probe(host: String) -> Result<StabilityReport, String> {
    tauri::async_runtime::spawn_blocking(move || {
        if !allowed_probe_host(&host) {
            return Err("Неизвестный узел диагностики".to_string());
        }
        STABILITY_DONE.store(0, Ordering::Relaxed);
        let mut samples = Vec::new();
        let sent = 30u32;
        for index in 1..=sent {
            if let Some(ms) = ping_once(&host) {
                samples.push(ms);
            }
            STABILITY_DONE.store(index, Ordering::Relaxed);
        }
        Ok(summarize_stability(&samples, sent))
    })
    .await
    .map_err(|e| format!("Ошибка потока теста стабильности: {e}"))?
}

#[derive(Serialize, Clone)]
struct DnsBenchRow {
    name: String,
    server: String,
    ms: Option<u32>,
    method: String,
}

fn build_dns_query_packet(tx_id: u16, domain: &str) -> Vec<u8> {
    let mut pkt = Vec::with_capacity(32);
    pkt.extend_from_slice(&tx_id.to_be_bytes());
    pkt.extend_from_slice(&0x0100u16.to_be_bytes()); // RD=1
    pkt.extend_from_slice(&1u16.to_be_bytes()); // QDCOUNT=1
    pkt.extend_from_slice(&0u16.to_be_bytes()); // ANCOUNT=0
    pkt.extend_from_slice(&0u16.to_be_bytes()); // NSCOUNT=0
    pkt.extend_from_slice(&0u16.to_be_bytes()); // ARCOUNT=0
    for label in domain.split('.').filter(|part| !part.is_empty()) {
        let bytes = label.as_bytes();
        let len = bytes.len().min(63);
        pkt.push(len as u8);
        pkt.extend_from_slice(&bytes[..len]);
    }
    pkt.push(0); // root label
    pkt.extend_from_slice(&1u16.to_be_bytes()); // QTYPE = A
    pkt.extend_from_slice(&1u16.to_be_bytes()); // QCLASS = IN
    pkt
}

fn is_valid_dns_response(pkt: &[u8], query: &[u8]) -> bool {
    const HEADER_LEN: usize = 12;
    if pkt.len() < query.len() {
        return false;
    }
    pkt[..2] == query[..2]
        && pkt[2] & 0xFA == 0x80 // Response to QUERY, without truncation
        && pkt[3] & 0x0F == 0
        && pkt[4..6] == [0, 1]
        && pkt[HEADER_LEN..query.len()].eq_ignore_ascii_case(&query[HEADER_LEN..])
}

pub(crate) fn query_dns_udp_ms(addr: SocketAddr, domain: &str, timeout: Duration) -> Option<u32> {
    static NEXT_TX_ID: AtomicU32 = AtomicU32::new(0x4E58);
    let tx_id = (NEXT_TX_ID.fetch_add(1, Ordering::Relaxed) & 0xFFFF) as u16;
    let packet = build_dns_query_packet(tx_id, domain);

    let bind_addr = if addr.is_ipv6() {
        "[::]:0"
    } else {
        "0.0.0.0:0"
    };
    let socket = UdpSocket::bind(bind_addr).ok()?;
    let _ = socket.set_read_timeout(Some(timeout));
    let _ = socket.set_write_timeout(Some(timeout));
    socket.connect(addr).ok()?;

    let started = Instant::now();
    socket.send(&packet).ok()?;
    let mut buf = [0u8; 512];
    let n = socket.recv(&mut buf).ok()?;
    if !is_valid_dns_response(&buf[..n], &packet) {
        return None;
    }
    Some(started.elapsed().as_millis().max(1) as u32)
}

fn time_dns_nslookup(server: Option<&str>) -> Option<u32> {
    let mut cmd = crate::windows_host::system_command("nslookup");
    cmd.arg("-timeout=2").arg("google.com");
    if let Some(server) = server {
        cmd.arg(server);
    }
    #[cfg(target_os = "windows")]
    cmd.creation_flags(CREATE_NO_WINDOW);
    let started = Instant::now();
    let output = cmd.output().ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&output.stdout).to_lowercase();
    if text.contains("timed out") || text.contains("превышен") || !text.contains("google.com")
    {
        return None;
    }
    Some(started.elapsed().as_millis().max(1) as u32)
}

fn detect_system_dns_socket() -> Option<SocketAddr> {
    let mut mon = net_monitor::NetworkMonitorState::new();
    let snap = mon.snapshot(None, false).ok()?;
    let active = snap
        .active_adapter_id
        .as_deref()
        .and_then(|id| snap.adapters.iter().find(|a| a.id == id))
        .or_else(|| snap.adapters.iter().find(|a| a.is_connected));
    let adapter = active?;
    for dns in &adapter.dns_servers {
        if let Ok(ip) = dns.trim().parse::<Ipv4Addr>() {
            return Some(SocketAddr::new(IpAddr::V4(ip), 53));
        }
    }
    None
}

#[tauri::command]
async fn benchmark_dns() -> Result<Vec<DnsBenchRow>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let system_dns = detect_system_dns_socket();
        let timeout = Duration::from_millis(1800);
        let mut rows = Vec::with_capacity(4);
        for (name, ip) in [
            ("Cloudflare DNS", Ipv4Addr::new(1, 1, 1, 1)),
            ("Google Public DNS", Ipv4Addr::new(8, 8, 8, 8)),
            ("Quad9", Ipv4Addr::new(9, 9, 9, 9)),
        ] {
            let addr = SocketAddr::new(IpAddr::V4(ip), 53);
            rows.push(DnsBenchRow {
                name: name.to_string(),
                server: ip.to_string(),
                ms: query_dns_udp_ms(addr, "google.com", timeout),
                method: "UDP DNS".to_string(),
            });
        }

        if let Some(sys_addr) = system_dns {
            rows.push(DnsBenchRow {
                name: "Текущий провайдер".to_string(),
                server: format!("{} (Системный)", sys_addr.ip()),
                ms: query_dns_udp_ms(sys_addr, "google.com", timeout),
                method: "UDP DNS".to_string(),
            });
        } else {
            rows.push(DnsBenchRow {
                name: "Текущий провайдер".to_string(),
                server: "Системный".to_string(),
                ms: time_dns_nslookup(None),
                method: "nslookup CLI".to_string(),
            });
        }
        rows
    })
    .await
    .map_err(|e| format!("Ошибка потока замера DNS: {e}"))
}

#[tauri::command]
async fn get_network_optimizer_status(
    state: State<'_, AppState>,
) -> Result<net_optimizer::NetworkOptimizerStatus, String> {
    let optimizer = Arc::clone(&state.net_optimizer);
    tauri::async_runtime::spawn_blocking(move || optimizer.get_status())
        .await
        .map_err(|e| format!("Ошибка потока проверки Network Optimizer: {e}"))?
}

#[tauri::command]
fn get_packet_priority(state: State<'_, AppState>) -> Result<bool, String> {
    state.net_optimizer.get_packet_priority()
}

#[tauri::command]
async fn set_packet_priority(state: State<'_, AppState>, enabled: bool) -> Result<String, String> {
    let opt = Arc::clone(&state.net_optimizer);
    tauri::async_runtime::spawn_blocking(move || opt.set_packet_priority(enabled))
        .await
        .map_err(|err| format!("Ошибка потока настройки приоритета пакетов: {err}"))?
}

#[tauri::command]
async fn tune_ethernet_adapter(state: State<'_, AppState>) -> Result<String, String> {
    let opt = Arc::clone(&state.net_optimizer);
    tauri::async_runtime::spawn_blocking(move || opt.tune_ethernet_adapter())
        .await
        .map_err(|e| format!("Ошибка потока настройки адаптера: {e}"))?
}

#[tauri::command]
async fn get_ethernet_tuned(state: State<'_, AppState>) -> Result<bool, String> {
    let opt = Arc::clone(&state.net_optimizer);
    tauri::async_runtime::spawn_blocking(move || opt.get_ethernet_tuned())
        .await
        .map_err(|e| format!("Ошибка потока проверки адаптера: {e}"))?
}

#[tauri::command]
async fn set_ethernet_tuned(state: State<'_, AppState>, enabled: bool) -> Result<String, String> {
    let opt = Arc::clone(&state.net_optimizer);
    tauri::async_runtime::spawn_blocking(move || opt.set_ethernet_tuned(enabled))
        .await
        .map_err(|e| format!("Ошибка потока переключения адаптера: {e}"))?
}

fn update_tray_ping(state: &AppState, ping_ms: Option<u32>, method: &str) {
    let Ok(guard) = state.tray_ping_item.lock() else {
        return;
    };
    let Some(item) = guard.as_ref() else {
        return;
    };
    let label = if let Some(ping_ms) = ping_ms {
        if method.is_empty() {
            format!("Ping: {ping_ms} ms")
        } else {
            format!("Ping ({method}): {ping_ms} ms")
        }
    } else {
        "Ping: нет сети".to_string()
    };
    let _ = item.set_text(label);
}

fn reveal_main_window(app: &tauri::AppHandle) {
    app.state::<ShowMainOnReady>()
        .0
        .store(false, Ordering::Relaxed);
    if let Some(hud) = app.get_webview_window("tray_hud") {
        let _ = set_tray_hud_visibility(&hud, false);
    }
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.show();
        if window.is_minimized().unwrap_or(false) {
            let _ = window.unminimize();
        }
        let _ = window.set_focus();
        let _ = window.emit_to("main", "aurora-window-visibility", true);
    }
}

struct ShowMainOnReady(AtomicBool);

#[tauri::command]
fn main_window_ready(window: tauri::WebviewWindow, show: State<'_, ShowMainOnReady>) {
    if window.label() == "main" && show.0.swap(false, Ordering::Relaxed) {
        reveal_main_window(window.app_handle());
    }
}

fn toggle_tray_hud(app: &tauri::AppHandle, icon_x: f64, icon_y: f64) {
    let Some(window) = app.get_webview_window("tray_hud") else {
        return;
    };
    if window.is_visible().unwrap_or(false) {
        let _ = set_tray_hud_visibility(&window, false);
        return;
    }
    let scale = window.scale_factor().unwrap_or(1.0);
    let width = 280.0 * scale;
    let height = 180.0 * scale;
    let x = (icon_x - width + 20.0).max(8.0) as i32;
    let y = (icon_y - height - 10.0).max(8.0) as i32;
    let _ = window.set_position(tauri::Position::Physical(tauri::PhysicalPosition { x, y }));
    if set_tray_hud_visibility(&window, true).is_ok() {
        let _ = window.set_focus();
    }
}

// ===================== Process Explorer =====================

#[derive(Default)]
struct ProcessNativeCounters {
    threads: Option<u32>,
    handles: Option<u32>,
    memory: Option<(u64, u64)>,
    history_threads: Option<u32>,
    exit_at: Option<u64>,
    #[cfg(windows)]
    creation: Option<win_process_ffi::FILETIME>,
    #[cfg(windows)]
    execution_ticks: Option<u64>,
    io: Option<Result<process_io::Observation, process_io::Failure>>,
}

#[cfg(target_os = "windows")]
mod win_proc_counters {
    use super::ProcessNativeCounters;
    use super::process_io::{Failure, Observation};
    use super::win_process_ffi::{FILETIME, GetLastError, filetime_ticks, filetime_to_unix_secs};
    use std::collections::HashMap;
    use std::ffi::c_void;

    const TH32CS_SNAPPROCESS: u32 = 0x00000002;
    const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
    const INVALID_HANDLE_VALUE: isize = -1;

    #[repr(C)]
    #[allow(non_snake_case)]
    struct PROCESSENTRY32W {
        dwSize: u32,
        cntUsage: u32,
        th32ProcessID: u32,
        th32DefaultHeapID: usize,
        th32ModuleID: u32,
        cntThreads: u32,
        th32ParentProcessID: u32,
        pcPriClassBase: i32,
        dwFlags: u32,
        szExeFile: [u16; 260],
    }

    #[repr(C)]
    #[derive(Default)]
    struct IoCounters {
        read_operations: u64,
        write_operations: u64,
        other_operations: u64,
        read_bytes: u64,
        write_bytes: u64,
        other_bytes: u64,
    }

    #[repr(C)]
    #[derive(Default)]
    struct MemoryCounters {
        size: u32,
        page_faults: u32,
        peak_working_set: usize,
        working_set: usize,
        peak_paged_pool: usize,
        paged_pool: usize,
        peak_non_paged_pool: usize,
        non_paged_pool: usize,
        pagefile: usize,
        peak_pagefile: usize,
        private_usage: usize,
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn K32GetProcessMemoryInfo(
            process: *mut c_void,
            counters: *mut MemoryCounters,
            size: u32,
        ) -> i32;
        fn GetSystemTimePreciseAsFileTime(time: *mut FILETIME);
        fn CreateToolhelp32Snapshot(dw_flags: u32, th32_process_id: u32) -> isize;
        fn Process32FirstW(h_snapshot: isize, lppe: *mut PROCESSENTRY32W) -> i32;
        fn Process32NextW(h_snapshot: isize, lppe: *mut PROCESSENTRY32W) -> i32;
        fn OpenProcess(desired_access: u32, inherit_handle: i32, process_id: u32) -> *mut c_void;
        fn GetProcessHandleCount(h_process: *mut c_void, pdw_handle_count: *mut u32) -> i32;
        fn GetProcessIoCounters(h_process: *mut c_void, counters: *mut IoCounters) -> i32;
        fn CloseHandle(handle: *mut c_void) -> i32;
    }

    fn read_io(
        handle: *mut c_void,
        creation: std::io::Result<FILETIME>,
    ) -> Result<Observation, Failure> {
        let creation =
            creation.map_err(|err| Failure::windows(err.raw_os_error().unwrap_or(31) as u32))?;
        let mut counts = IoCounters::default();
        unsafe {
            if GetProcessIoCounters(handle, &mut counts) == 0 {
                return Err(Failure::windows(GetLastError()));
            }
        }
        Ok(Observation {
            started: filetime_to_unix_secs(creation),
            creation_ticks: filetime_ticks(creation),
            read_bytes: counts.read_bytes,
            written_bytes: counts.write_bytes,
        })
    }

    pub(super) fn time_ticks() -> u64 {
        let mut time = FILETIME::default();
        unsafe { GetSystemTimePreciseAsFileTime(&mut time) };
        filetime_ticks(time)
    }

    pub(super) fn collect(
        pids: &[u32],
        with_io: bool,
        history_cutoff: u64,
    ) -> HashMap<u32, ProcessNativeCounters> {
        let mut threads_by_pid: HashMap<u32, u32> = HashMap::with_capacity(pids.len());
        let threads_at = time_ticks();
        unsafe {
            let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
            if snap != 0 && snap != INVALID_HANDLE_VALUE {
                let mut entry = std::mem::zeroed::<PROCESSENTRY32W>();
                entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
                if Process32FirstW(snap, &mut entry) != 0 {
                    loop {
                        threads_by_pid.insert(entry.th32ProcessID, entry.cntThreads);
                        if Process32NextW(snap, &mut entry) == 0 {
                            break;
                        }
                    }
                }
                CloseHandle(snap as *mut c_void);
            }
        }

        let mut out = HashMap::with_capacity(pids.len());
        for &pid in pids {
            let mut values = ProcessNativeCounters {
                threads: threads_by_pid.get(&pid).copied(),
                ..Default::default()
            };
            if pid > 4 {
                unsafe {
                    let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
                    if !h.is_null() {
                        let mut count = 0;
                        if GetProcessHandleCount(h, &mut count) != 0 {
                            values.handles = Some(count);
                        }
                        let times = super::win_process_ffi::query_handle_observation(h);
                        if let Ok((creation, execution, exit_at)) = &times {
                            values.creation = Some(*creation);
                            values.execution_ticks = Some(*execution);
                            if filetime_ticks(*creation) <= history_cutoff {
                                let size = std::mem::size_of::<MemoryCounters>() as u32;
                                let mut memory = MemoryCounters {
                                    size,
                                    ..Default::default()
                                };
                                if K32GetProcessMemoryInfo(h, &mut memory, size) != 0 {
                                    values.memory = Some((
                                        memory.working_set as u64,
                                        memory.private_usage as u64,
                                    ));
                                }
                                values.history_threads = if filetime_ticks(*creation) <= threads_at
                                {
                                    values.threads
                                } else {
                                    None
                                };
                                values.exit_at = *exit_at;
                            }
                        }
                        if with_io {
                            values.io = Some(read_io(h, times.map(|(creation, _, _)| creation)));
                        }
                        CloseHandle(h);
                    } else if with_io {
                        values.io = Some(Err(Failure::windows(GetLastError())));
                    }
                }
            }
            out.insert(pid, values);
        }
        out
    }
}

#[cfg(not(target_os = "windows"))]
mod win_proc_counters {
    use super::ProcessNativeCounters;
    use std::collections::HashMap;
    pub(super) fn time_ticks() -> u64 {
        0
    }
    pub(super) fn collect(
        _pids: &[u32],
        _with_io: bool,
        _history_cutoff: u64,
    ) -> HashMap<u32, ProcessNativeCounters> {
        HashMap::new()
    }
}

fn process_status_ru(status: sysinfo::ProcessStatus) -> String {
    match status {
        sysinfo::ProcessStatus::Run => "Активен".to_string(),
        sysinfo::ProcessStatus::Sleep | sysinfo::ProcessStatus::Idle => "Ожидание".to_string(),
        sysinfo::ProcessStatus::Stop => "Приостановлен".to_string(),
        sysinfo::ProcessStatus::Zombie | sysinfo::ProcessStatus::Dead => "Завершается".to_string(),
        other => format!("{other:?}"),
    }
}

#[cfg(windows)]
fn process_window_pids() -> HashSet<u32> {
    use std::ffi::c_void;
    type Window = *mut c_void;
    #[link(name = "user32")]
    unsafe extern "system" {
        fn EnumWindows(
            callback: unsafe extern "system" fn(Window, isize) -> i32,
            data: isize,
        ) -> i32;
        fn IsWindowVisible(window: Window) -> i32;
        fn GetWindow(window: Window, command: u32) -> Window;
        fn GetWindowLongW(window: Window, index: i32) -> i32;
        fn GetWindowThreadProcessId(window: Window, pid: *mut u32) -> u32;
    }
    unsafe extern "system" fn collect(window: Window, data: isize) -> i32 {
        const GW_OWNER: u32 = 4;
        const GWL_EXSTYLE: i32 = -20;
        const WS_EX_TOOLWINDOW: i32 = 0x80;
        unsafe {
            if IsWindowVisible(window) != 0
                && GetWindow(window, GW_OWNER).is_null()
                && GetWindowLongW(window, GWL_EXSTYLE) & WS_EX_TOOLWINDOW == 0
            {
                let mut pid = 0;
                if GetWindowThreadProcessId(window, &mut pid) != 0 && pid > 0 {
                    (&mut *(data as *mut HashSet<u32>)).insert(pid);
                }
            }
        }
        1
    }
    let mut pids = HashSet::new();
    // EnumWindows calls the callback synchronously, while the set is alive.
    unsafe { EnumWindows(collect, &mut pids as *mut _ as isize) };
    pids
}

#[cfg(not(windows))]
fn process_window_pids() -> HashSet<u32> {
    HashSet::new()
}

fn compute_process_tree_counts(
    procs: &[(u32, Option<u32>, u64, String)],
    target_pid: u32,
) -> (Option<u32>, usize, usize) {
    let mut by_pid: HashMap<u32, (Option<u32>, u64, &str)> = HashMap::with_capacity(procs.len());
    for (pid, ppid, start_time, name) in procs {
        if *pid == 0 {
            continue;
        }
        let replace = by_pid
            .get(pid)
            .map(|&(_, prev_start, _)| *start_time >= prev_start)
            .unwrap_or(true);
        if replace {
            by_pid.insert(*pid, (*ppid, *start_time, name.as_str()));
        }
    }

    let mut pids: Vec<u32> = by_pid.keys().copied().collect();
    pids.sort_unstable();

    let mut tree_parent_of: HashMap<u32, u32> = HashMap::with_capacity(by_pid.len());
    let mut children_of: HashMap<u32, Vec<u32>> = HashMap::new();

    for &pid in &pids {
        let Some(&(ppid_opt, child_start, _)) = by_pid.get(&pid) else {
            continue;
        };
        let Some(ppid) = ppid_opt else {
            continue;
        };
        if ppid == 0 || ppid == pid {
            continue;
        }
        let Some(&(_, parent_start, _)) = by_pid.get(&ppid) else {
            continue;
        };
        // Защита от переиспользования PID: родитель не мог стартовать позже дочернего процесса
        if parent_start != 0 && child_start != 0 && parent_start > child_start {
            continue;
        }
        // Проверка на циклы по уже принятой цепи предков
        let mut creates_cycle = false;
        let mut cursor = Some(ppid);
        let mut steps = 0usize;
        while let Some(curr) = cursor {
            if curr == pid || steps > pids.len() {
                creates_cycle = true;
                break;
            }
            cursor = tree_parent_of.get(&curr).copied();
            steps += 1;
        }
        if creates_cycle {
            continue;
        }
        tree_parent_of.insert(pid, ppid);
        children_of.entry(ppid).or_default().push(pid);
    }

    let validated_real_parent = tree_parent_of.get(&target_pid).copied();
    let direct_children = children_of.get(&target_pid).map(|v| v.len()).unwrap_or(0);

    let mut total_descendants = 0usize;
    if let Some(direct_list) = children_of.get(&target_pid) {
        let mut visited: HashSet<u32> = HashSet::new();
        visited.insert(target_pid);
        let mut stack: Vec<u32> = direct_list.clone();
        while let Some(curr) = stack.pop() {
            if !visited.insert(curr) {
                continue;
            }
            total_descendants += 1;
            if let Some(grandkids) = children_of.get(&curr) {
                stack.extend_from_slice(grandkids);
            }
        }
    }

    (validated_real_parent, direct_children, total_descendants)
}

#[tauri::command]
async fn get_process_list(
    app: tauri::AppHandle,
    force: Option<bool>,
) -> Result<Vec<ProcessItem>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        state
            .process_intelligence
            .refresh(&state, true, force.unwrap_or(false))
            .map(|list| (*list).clone())
    })
    .await
    .map_err(|e| format!("Ошибка потока чтения процессов: {e}"))?
}

struct ProcessReading {
    list: Vec<ProcessItem>,
    native: HashMap<u32, ProcessNativeCounters>,
    logical_cpus: usize,
    ram_used: Option<u64>,
    instant: Instant,
    history_cutoff: u64,
}

fn sample_process_list(state: &AppState) -> Result<ProcessReading, String> {
    let io_sample = &state.process_io_sample;
    let sys_arc = &state.sys;
    let pid_cache_arc = &state.pid_cache;
    let history_cutoff = win_proc_counters::time_ticks();
    let (mut list, logical_cpus, ram_used) = {
        let mut sys = sys_arc
            .lock()
            .map_err(|_| "Системный монитор заблокирован".to_string())?;

        sys.refresh_processes_specifics(
            sysinfo::ProcessesToUpdate::All,
            true,
            sysinfo::ProcessRefreshKind::nothing()
                .with_memory()
                .with_cpu()
                .with_exe(sysinfo::UpdateKind::OnlyIfNotSet),
        );
        let logical_cpus = match sys.cpus().len() {
            0 => std::thread::available_parallelism()
                .map(usize::from)
                .unwrap_or(1),
            count => count,
        };

        let list: Vec<ProcessItem> = sys
            .processes()
            .values()
            .filter(|p| p.pid().as_u32() != 0)
            .map(|p| ProcessItem {
                has_main_window: false,
                pid: p.pid().as_u32(),
                parent_pid: p.parent().map(|pp| pp.as_u32()),
                name: p.name().to_string_lossy().to_string(),
                exe_path: p
                    .exe()
                    .map(|e| e.to_string_lossy().to_string())
                    .unwrap_or_default(),
                cpu_usage: None,
                memory_mb: p.memory() as f64 / 1024.0 / 1024.0,
                disk_read_bytes_sec: 0.0,
                disk_write_bytes_sec: 0.0,
                disk_status: process_io::Status::Unavailable,
                disk_error_code: None,
                run_time_sec: p.run_time(),
                start_time: p.start_time(),
                creation_filetime: None,
                thread_count: None,
                handle_count: None,
                status: process_status_ru(p.status()),
            })
            .collect();
        sys.refresh_memory();
        let ram_used = (sys.total_memory() > 0).then(|| sys.used_memory());
        (list, logical_cpus, ram_used)
    };

    #[cfg(windows)]
    let suspended = PROCESS_SUSPENSIONS
        .lock()
        .map(|mut leases| {
            leases.retain(|_, lease| unsafe {
                win_process_ffi::WaitForSingleObject(lease.process.0, 0) != 0
            });
            leases.keys().cloned().collect::<HashSet<_>>()
        })
        .unwrap_or_default();

    let all_pids: Vec<u32> = list.iter().map(|item| item.pid).collect();
    let visible_windows = process_window_pids();
    let at = Instant::now();
    let counters = win_proc_counters::collect(&all_pids, true, history_cutoff);
    {
        let mut previous = io_sample
            .lock()
            .map_err(|_| "Состояние процессов заблокировано".to_string())?;
        let live: HashMap<_, _> = list
            .iter()
            .map(|item| (item.pid, item.start_time))
            .collect();
        previous.retain(|pid, started| live.get(&pid) == Some(&started));
        for item in &mut list {
            item.has_main_window = visible_windows.contains(&item.pid);
            if let Some(counters) = counters.get(&item.pid) {
                item.thread_count = counters.threads;
                item.handle_count = counters.handles;
                #[cfg(windows)]
                if let Some(creation) = counters
                    .creation
                    .filter(|time| win_process_ffi::filetime_to_unix_secs(*time) == item.start_time)
                {
                    let creation_ticks = win_process_ffi::filetime_ticks(creation);
                    let filetime = creation_ticks.to_string();
                    if let Some(execution_ticks) = counters.execution_ticks {
                        item.cpu_usage = previous.measure_cpu(
                            item.pid,
                            process_io::CpuObservation {
                                started: item.start_time,
                                creation_ticks,
                                execution_ticks,
                            },
                            at,
                            logical_cpus,
                        );
                    }
                    if suspended.contains(&(item.pid, filetime.clone())) {
                        item.status = "Приостановлен".into();
                    }
                    item.creation_filetime = Some(filetime);
                }
                let rates = previous.measure(item.pid, item.start_time, counters.io, at);
                item.disk_read_bytes_sec = rates.read;
                item.disk_write_bytes_sec = rates.written;
                item.disk_status = rates.status;
                item.disk_error_code = rates.code;
            }
        }
    }

    if let Ok(mut pid_guard) = pid_cache_arc.lock() {
        pid_guard.clear();
        pid_guard.insert(0, ("System Idle Process".to_string(), String::new()));
        pid_guard.insert(4, ("System".to_string(), String::new()));
        for item in &list {
            pid_guard.insert(item.pid, (item.name.clone(), item.exe_path.clone()));
        }
    }

    Ok(ProcessReading {
        list,
        native: counters,
        logical_cpus,
        ram_used,
        instant: at,
        history_cutoff,
    })
}

#[tauri::command]
async fn get_process_labels(
    state: State<'_, AppState>,
    targets: Vec<ProcessTargetIdentity>,
) -> Result<Vec<process_labels::ProcessLabels>, String> {
    if targets.len() > 128 {
        return Err("Слишком много процессов в запросе".into());
    }
    let system = Arc::clone(&state.sys);
    tauri::async_runtime::spawn_blocking(move || {
        let inputs: Vec<_> = {
            let system = system.lock().map_err(|e| e.to_string())?;
            targets
                .iter()
                .map(|target| {
                    let process = system.process(sysinfo::Pid::from_u32(target.pid))?;
                    (target.start_time != 0
                        && process.start_time() == target.start_time
                        && process
                            .name()
                            .to_string_lossy()
                            .eq_ignore_ascii_case(&target.name))
                    .then(|| {
                        (
                            target.pid,
                            target.start_time,
                            process.exe().map(Path::to_path_buf),
                        )
                    })
                })
                .collect()
        };
        Ok(inputs
            .into_iter()
            .map(|input| {
                #[cfg(windows)]
                if let Some((pid, start_time, path)) = input {
                    return process_labels::ProcessLabels {
                        owner: process_labels::windows_labels::owner(pid, start_time),
                        description: path
                            .as_deref()
                            .and_then(process_labels::windows_labels::description),
                    };
                }
                #[cfg(not(windows))]
                let _ = input;
                process_labels::ProcessLabels::default()
            })
            .collect())
    })
    .await
    .map_err(|e| format!("Не удалось прочитать сведения о процессах: {e}"))?
}

#[tauri::command]
async fn get_process_details(
    state: State<'_, AppState>,
    target: ProcessTargetIdentity,
) -> Result<ProcessDetails, String> {
    let system = Arc::clone(&state.sys);
    tauri::async_runtime::spawn_blocking(move || {
        let mut details = read_process_details(&system, &target)?;
        let counters = win_proc_counters::collect(&[target.pid], false, 0);
        if let Some(counters) = counters.get(&target.pid) {
            details.thread_count = counters.threads;
            details.handle_count = counters.handles;
        }
        Ok(details)
    })
    .await
    .map_err(|err| format!("Ошибка потока чтения свойств процесса: {err}"))?
}

fn matches_details_target(
    target: &ProcessTargetIdentity,
    start_time: u64,
    name: &str,
    path: &str,
) -> bool {
    target.start_time == start_time
        && target.name.eq_ignore_ascii_case(name)
        && target
            .exe_path
            .as_deref()
            .is_none_or(|expected| expected.eq_ignore_ascii_case(path))
}

#[cfg(test)]
#[test]
fn process_details_reject_reused_pids_and_mismatched_executables() {
    let target = ProcessTargetIdentity {
        pid: 12_345,
        name: "worker.exe".into(),
        start_time: 1000,
        creation_filetime: None,
        exe_path: Some(r"C:\Apps\worker.exe".into()),
    };
    assert!(matches_details_target(
        &target,
        1000,
        "Worker.exe",
        r"C:\apps\WORKER.EXE"
    ));
    assert!(!matches_details_target(
        &target,
        1001,
        "worker.exe",
        r"C:\Apps\worker.exe"
    ));
    assert!(!matches_details_target(
        &target,
        1000,
        "worker.exe",
        r"C:\Other\worker.exe"
    ));
}

fn display_process_argument(arg: &str) -> String {
    if !arg.is_empty() && !arg.contains('"') && !arg.chars().any(char::is_whitespace) {
        return arg.to_string();
    }
    let mut result = String::from("\"");
    let mut slashes = 0;
    for ch in arg.chars() {
        if ch == '\\' {
            slashes += 1;
            continue;
        }
        result.extend(std::iter::repeat_n(
            '\\',
            if ch == '"' { slashes * 2 + 1 } else { slashes },
        ));
        slashes = 0;
        result.push(ch);
    }
    result.extend(std::iter::repeat_n('\\', slashes * 2));
    result.push('"');
    result
}

fn read_process_details(
    system: &Mutex<System>,
    target: &ProcessTargetIdentity,
) -> Result<ProcessDetails, String> {
    let pid = target.pid;
    let mut sys = system
        .lock()
        .map_err(|_| "Системный монитор заблокирован".to_string())?;
    let key = sysinfo::Pid::from_u32(pid);
    #[cfg(windows)]
    let verified_handle = if let Some(expected) = target.creation_filetime.as_deref() {
        use win_process_ffi::*;
        let raw = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
        if raw.is_null() {
            return Err(format!(
                "Свойства PID {pid} недоступны: {}",
                std::io::Error::last_os_error()
            ));
        }
        let handle = ScopedHandle(raw);
        let actual = query_handle_creation(raw)
            .map_err(|err| format!("Не удалось проверить PID {pid}: {err}"))?;
        if expected.parse::<u64>().ok() != Some(filetime_ticks(actual)) {
            return Err(format!("Идентичность PID {pid} изменилась"));
        }
        Some(handle)
    } else {
        None
    };
    sys.refresh_processes_specifics(
        sysinfo::ProcessesToUpdate::Some(&[key]),
        true,
        sysinfo::ProcessRefreshKind::nothing()
            .with_cmd(sysinfo::UpdateKind::Always)
            .with_cwd(sysinfo::UpdateKind::Always)
            .with_exe(sysinfo::UpdateKind::OnlyIfNotSet)
            .with_memory(),
    );
    #[cfg(windows)]
    if let Some(handle) = verified_handle.as_ref() {
        let mut exit_code = 0;
        if unsafe { win_process_ffi::GetExitCodeProcess(handle.0, &mut exit_code) } == 0
            || exit_code != win_process_ffi::STILL_ACTIVE
        {
            return Err(format!("Процесс PID {pid} завершился во время чтения"));
        }
    }
    let proc_ref = sys
        .processes()
        .get(&key)
        .ok_or_else(|| format!("Процесс PID {pid} уже завершён или не найден"))?;
    let name = proc_ref.name().to_string_lossy().into_owned();
    let exe_path = proc_ref
        .exe()
        .map(|path| path.to_string_lossy().into_owned())
        .unwrap_or_default();
    if !matches_details_target(target, proc_ref.start_time(), &name, &exe_path) {
        return Err(format!("PID {pid} теперь принадлежит другому процессу"));
    }
    let cpu_count = sys.cpus().len().max(1) as f32;

    let tree_snapshot: Vec<(u32, Option<u32>, u64, String)> = sys
        .processes()
        .values()
        .map(|p| {
            (
                p.pid().as_u32(),
                p.parent().map(|pp| pp.as_u32()),
                p.start_time(),
                p.name().to_string_lossy().to_string(),
            )
        })
        .collect();
    let (parent_pid, child_count, total_descendants) =
        compute_process_tree_counts(&tree_snapshot, pid);
    let parent_name = parent_pid.and_then(|ppid| {
        sys.processes()
            .get(&sysinfo::Pid::from_u32(ppid))
            .map(|p| p.name().to_string_lossy().to_string())
    });
    let command_line = proc_ref
        .cmd()
        .iter()
        .map(|arg| display_process_argument(&arg.to_string_lossy()))
        .collect::<Vec<_>>()
        .join(" ");

    let working_dir = proc_ref
        .cwd()
        .map(|path| path.to_string_lossy().into_owned())
        .unwrap_or_default();
    let inspection_note = (command_line.is_empty() || working_dir.is_empty()).then(||
        "Windows не предоставила часть параметров. Процесс может быть защищён или недоступен текущему сеансу.".to_string()
    );
    Ok(ProcessDetails {
        pid,
        parent_pid,
        parent_name,
        name,
        exe_path,
        command_line,
        working_dir,
        inspection_note,
        status: process_status_ru(proc_ref.status()),
        cpu_usage: (proc_ref.cpu_usage() / cpu_count).clamp(0.0, 100.0),
        memory_mb: proc_ref.memory() as f64 / 1024.0 / 1024.0,
        virtual_memory_mb: proc_ref.virtual_memory() as f64 / 1024.0 / 1024.0,
        run_time_sec: proc_ref.run_time(),
        start_time: proc_ref.start_time(),
        thread_count: None,
        handle_count: None,
        child_count,
        total_descendants,
    })
}

const PROCESS_ICON_CACHE_LIMIT: usize = 512;

#[derive(Default)]
struct ProcessIconCache {
    entries: HashMap<String, String>,
    admitted: VecDeque<String>,
}

impl ProcessIconCache {
    fn insert(&mut self, key: String, icon: String) {
        if self.entries.contains_key(&key) {
            return;
        }
        if self.entries.len() == PROCESS_ICON_CACHE_LIMIT
            && let Some(oldest) = self.admitted.pop_front()
        {
            self.entries.remove(&oldest);
        }
        self.admitted.push_back(key.clone());
        self.entries.insert(key, icon);
    }
}

#[tauri::command]
async fn get_process_icons(
    state: State<'_, AppState>,
    paths: Vec<String>,
) -> Result<HashMap<String, Option<String>>, String> {
    if paths.len() > PROCESS_ICON_CACHE_LIMIT {
        return Err("Превышен размер запроса иконок процессов".into());
    }
    let cache = Arc::clone(&state.icon_cache);
    let system = Arc::clone(&state.sys);
    tauri::async_runtime::spawn_blocking(move || {
        let requested: HashSet<_> = paths
            .into_iter()
            .filter(|path| !path.is_empty())
            .map(|path| path.to_lowercase())
            .collect();
        let known: HashMap<_, _> = system
            .lock()
            .map_err(|_| "Системный монитор заблокирован")?
            .processes()
            .values()
            .filter_map(|item| item.exe())
            .filter(|path| path.is_absolute())
            .map(|path| path.to_string_lossy().into_owned())
            .filter_map(|path| {
                let key = path.to_lowercase();
                requested.contains(&key).then_some((key, path))
            })
            .collect();
        Ok(known
            .into_iter()
            .map(|(key, path)| (key, cached_process_icon(&cache, &path)))
            .collect())
    })
    .await
    .map_err(|err| format!("Ошибка загрузки иконок процессов: {err}"))?
}

fn cached_process_icon(cache: &Mutex<ProcessIconCache>, path: &str) -> Option<String> {
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return None;
    }
    let key = trimmed.to_lowercase();

    if let Ok(guard) = cache.lock() {
        if let Some(hit) = guard.entries.get(&key) {
            return if hit.is_empty() {
                None
            } else {
                Some(hit.clone())
            };
        }
    }

    let encoded = extract_exe_icon_png_base64(trimmed).unwrap_or_default();
    if let Ok(mut guard) = cache.lock() {
        guard.insert(key, encoded.clone());
    }
    if encoded.is_empty() {
        None
    } else {
        Some(encoded)
    }
}

#[cfg(not(target_os = "windows"))]
fn extract_exe_icon_png_base64(_path: &str) -> Option<String> {
    None
}

#[cfg(target_os = "windows")]
fn extract_exe_icon_png_base64(path: &str) -> Option<String> {
    extract_file_icon_png_base64(path, None)
}

#[cfg(windows)]
fn extract_file_icon_png_base64(path: &str, index: Option<i32>) -> Option<String> {
    use std::ffi::c_void;

    #[repr(C)]
    struct ShFileInfoW {
        h_icon: isize,
        i_icon: i32,
        dw_attributes: u32,
        sz_display_name: [u16; 260],
        sz_type_name: [u16; 80],
    }

    #[repr(C)]
    struct IconInfo {
        f_icon: i32,
        x_hotspot: u32,
        y_hotspot: u32,
        hbm_mask: isize,
        hbm_color: isize,
    }

    #[repr(C)]
    struct Bitmap {
        bm_type: i32,
        bm_width: i32,
        bm_height: i32,
        bm_width_bytes: i32,
        bm_planes: u16,
        bm_bits_pixel: u16,
        bm_bits: *mut c_void,
    }

    #[repr(C)]
    struct BitmapInfoHeader {
        bi_size: u32,
        bi_width: i32,
        bi_height: i32,
        bi_planes: u16,
        bi_bit_count: u16,
        bi_compression: u32,
        bi_size_image: u32,
        bi_x_pels_per_meter: i32,
        bi_y_pels_per_meter: i32,
        bi_clr_used: u32,
        bi_clr_important: u32,
    }

    #[link(name = "shell32")]
    unsafe extern "system" {
        fn ExtractIconExW(
            path: *const u16,
            index: i32,
            large: *mut isize,
            small: *mut isize,
            count: u32,
        ) -> u32;
        fn SHGetFileInfoW(
            path: *const u16,
            file_attributes: u32,
            info: *mut ShFileInfoW,
            info_size: u32,
            flags: u32,
        ) -> usize;
    }

    #[link(name = "user32")]
    unsafe extern "system" {
        fn DestroyIcon(icon: isize) -> i32;
        fn GetIconInfo(icon: isize, info: *mut IconInfo) -> i32;
        fn GetDC(hwnd: isize) -> isize;
        fn ReleaseDC(hwnd: isize, hdc: isize) -> i32;
    }

    #[link(name = "gdi32")]
    unsafe extern "system" {
        fn GetObjectW(handle: isize, size: i32, out: *mut c_void) -> i32;
        fn CreateCompatibleDC(hdc: isize) -> isize;
        fn DeleteDC(hdc: isize) -> i32;
        fn GetDIBits(
            hdc: isize,
            bitmap: isize,
            start: u32,
            lines: u32,
            bits: *mut c_void,
            info: *mut BitmapInfoHeader,
            usage: u32,
        ) -> i32;
        fn DeleteObject(handle: isize) -> i32;
    }

    const SHGFI_ICON: u32 = 0x0000_0100;
    const SHGFI_SMALLICON: u32 = 0x0000_0001;

    let mut wide: Vec<u16> = path.encode_utf16().collect();
    wide.push(0);

    unsafe {
        let icon = if let Some(index) = index {
            let mut icon = 0;
            let count = ExtractIconExW(wide.as_ptr(), index, &mut icon, std::ptr::null_mut(), 1);
            if count != 1 || icon == 0 {
                if icon != 0 {
                    DestroyIcon(icon);
                }
                crate::startup::disabled_exe_icon(&wide)?
            } else {
                icon
            }
        } else {
            let mut info: ShFileInfoW = std::mem::zeroed();
            let ok = SHGetFileInfoW(
                wide.as_ptr(),
                0,
                &mut info,
                std::mem::size_of::<ShFileInfoW>() as u32,
                SHGFI_ICON | SHGFI_SMALLICON,
            );
            if ok == 0 || info.h_icon == 0 {
                return None;
            }
            info.h_icon
        };

        let mut icon_info: IconInfo = std::mem::zeroed();
        if GetIconInfo(icon, &mut icon_info) == 0 || icon_info.hbm_color == 0 {
            if icon_info.hbm_mask != 0 {
                DeleteObject(icon_info.hbm_mask);
            }
            if icon_info.hbm_color != 0 {
                DeleteObject(icon_info.hbm_color);
            }
            DestroyIcon(icon);
            return None;
        }

        let mut bitmap: Bitmap = std::mem::zeroed();
        let got = GetObjectW(
            icon_info.hbm_color,
            std::mem::size_of::<Bitmap>() as i32,
            &mut bitmap as *mut Bitmap as *mut c_void,
        );
        let width = bitmap.bm_width;
        let height = bitmap.bm_height.abs();
        if got == 0 || width <= 0 || height <= 0 || width > 256 || height > 256 {
            DeleteObject(icon_info.hbm_color);
            if icon_info.hbm_mask != 0 {
                DeleteObject(icon_info.hbm_mask);
            }
            DestroyIcon(icon);
            return None;
        }

        let screen = GetDC(0);
        let mem_dc = CreateCompatibleDC(screen);
        let mut header = BitmapInfoHeader {
            bi_size: std::mem::size_of::<BitmapInfoHeader>() as u32,
            bi_width: width,
            bi_height: -height,
            bi_planes: 1,
            bi_bit_count: 32,
            bi_compression: 0,
            bi_size_image: 0,
            bi_x_pels_per_meter: 0,
            bi_y_pels_per_meter: 0,
            bi_clr_used: 0,
            bi_clr_important: 0,
        };
        let mut pixels = vec![0u8; (width as usize) * (height as usize) * 4];
        let lines = GetDIBits(
            mem_dc,
            icon_info.hbm_color,
            0,
            height as u32,
            pixels.as_mut_ptr() as *mut c_void,
            &mut header,
            0,
        );
        DeleteDC(mem_dc);
        ReleaseDC(0, screen);
        DeleteObject(icon_info.hbm_color);
        if icon_info.hbm_mask != 0 {
            DeleteObject(icon_info.hbm_mask);
        }
        DestroyIcon(icon);

        if lines == 0 {
            return None;
        }

        for px in pixels.chunks_exact_mut(4) {
            px.swap(0, 2);
        }

        encode_rgba_png_base64(width as u32, height as u32, &pixels)
    }
}

fn encode_rgba_png_base64(width: u32, height: u32, rgba: &[u8]) -> Option<String> {
    let mut cursor = std::io::Cursor::new(Vec::new());
    let mut encoder = png::Encoder::new(&mut cursor, width, height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().ok()?;
    writer.write_image_data(rgba).ok()?;
    drop(writer);
    Some(base64_encode(&cursor.into_inner()))
}

fn base64_encode(data: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity((data.len() + 2) / 3 * 4);
    let mut index = 0;
    while index + 3 <= data.len() {
        let n = ((data[index] as u32) << 16)
            | ((data[index + 1] as u32) << 8)
            | (data[index + 2] as u32);
        out.push(TABLE[((n >> 18) & 63) as usize] as char);
        out.push(TABLE[((n >> 12) & 63) as usize] as char);
        out.push(TABLE[((n >> 6) & 63) as usize] as char);
        out.push(TABLE[(n & 63) as usize] as char);
        index += 3;
    }
    if index < data.len() {
        let remain = data.len() - index;
        let mut n = (data[index] as u32) << 16;
        if remain == 2 {
            n |= (data[index + 1] as u32) << 8;
        }
        out.push(TABLE[((n >> 18) & 63) as usize] as char);
        out.push(TABLE[((n >> 12) & 63) as usize] as char);
        if remain == 2 {
            out.push(TABLE[((n >> 6) & 63) as usize] as char);
            out.push('=');
        } else {
            out.push('=');
            out.push('=');
        }
    }
    out
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct ProcessTargetIdentity {
    pub pid: u32,
    pub start_time: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub creation_filetime: Option<String>,
    pub name: String,
    #[serde(default)]
    pub exe_path: Option<String>,
}

const PROTECTED_PROCESS_STEMS: &[&str] = &[
    "system",
    "system idle process",
    "idle",
    "registry",
    "memory compression",
    "secure system",
    "smss",
    "csrss",
    "wininit",
    "services",
    "lsass",
    "lsaiso",
    "winlogon",
    "dwm",
    "fontdrvhost",
    "sihost",
    "svchost",
    "explorer",
    "nexus",
    "nexus-hwmon",
    "aurora",
    "aurora-hwmon",
];

fn normalize_process_stem(raw: &str) -> String {
    let base = raw.trim().rsplit(['\\', '/']).next().unwrap_or("");
    let lower = base.to_ascii_lowercase();
    lower.strip_suffix(".exe").unwrap_or(&lower).to_string()
}

fn active_hwmon_sidecar_pid(state: &AppState) -> Option<u32> {
    state
        .hw_sidecar_child
        .lock()
        .ok()
        .and_then(|g| g.as_ref().map(|c| c.id()))
}

fn check_process_not_protected(
    pid: u32,
    name: &str,
    exe_path: Option<&str>,
    sidecar_pid: Option<u32>,
) -> Result<(), String> {
    if pid == 0 || pid == 4 {
        return Err("Системный процесс ядра Windows защищён от изменения".to_string());
    }
    if pid == std::process::id() {
        return Err("Нельзя применить действие к самой AURORA".to_string());
    }
    if sidecar_pid == Some(pid) {
        return Err("Системный сервис телеметрии AURORA защищён от изменения".to_string());
    }

    let stem_from_name = normalize_process_stem(name);
    if !stem_from_name.is_empty() && PROTECTED_PROCESS_STEMS.contains(&stem_from_name.as_str()) {
        return Err(format!(
            "Системный процесс Windows ({name}) защищён от завершения и приостановки"
        ));
    }

    if let Some(path) = exe_path {
        if !path.trim().is_empty() {
            let stem_from_path = normalize_process_stem(path);
            if !stem_from_path.is_empty()
                && PROTECTED_PROCESS_STEMS.contains(&stem_from_path.as_str())
            {
                return Err(format!(
                    "Исполняемый файл системы Windows ({path}) защищён от изменения"
                ));
            }
        }
    }

    Ok(())
}

// Минимальный FFI к kernel32 для проверки идентичности/критичности процесса и работы через verified HANDLE
#[cfg(target_os = "windows")]
mod win_process_ffi {
    use std::ffi::c_void;

    pub type Handle = *mut c_void;
    pub const PROCESS_TERMINATE: u32 = 0x0001;
    pub const PROCESS_SUSPEND_RESUME: u32 = 0x0800;
    pub const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
    pub const STILL_ACTIVE: u32 = 259;

    #[repr(C)]
    #[derive(Copy, Clone, Default)]
    #[allow(non_snake_case)]
    pub struct FILETIME {
        pub dwLowDateTime: u32,
        pub dwHighDateTime: u32,
    }

    pub struct ScopedHandle(pub Handle);

    // This is an owned process/kernel handle; Windows handles are process-wide.
    unsafe impl Send for ScopedHandle {}

    impl Drop for ScopedHandle {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe {
                    CloseHandle(self.0);
                }
                self.0 = std::ptr::null_mut();
            }
        }
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        pub fn OpenProcess(desired_access: u32, inherit_handle: i32, process_id: u32) -> Handle;
        pub fn CloseHandle(handle: Handle) -> i32;
        pub fn TerminateProcess(handle: Handle, exit_code: u32) -> i32;
        pub fn GetProcessTimes(
            handle: Handle,
            creation_time: *mut FILETIME,
            exit_time: *mut FILETIME,
            kernel_time: *mut FILETIME,
            user_time: *mut FILETIME,
        ) -> i32;
        pub fn QueryFullProcessImageNameW(
            handle: Handle,
            flags: u32,
            exe_name: *mut u16,
            size: *mut u32,
        ) -> i32;
        pub fn IsProcessCritical(handle: Handle, critical: *mut i32) -> i32;
        pub fn WaitForSingleObject(handle: Handle, milliseconds: u32) -> u32;
        pub fn GetExitCodeProcess(handle: Handle, exit_code: *mut u32) -> i32;
        pub fn GetModuleHandleW(module_name: *const u16) -> Handle;
        pub fn GetProcAddress(module: Handle, proc_name: *const u8) -> *mut c_void;
        pub fn GetLastError() -> u32;
    }

    pub fn filetime_to_unix_secs(ft: FILETIME) -> u64 {
        const WINDOWS_TICK: u64 = 10_000_000;
        const SEC_TO_UNIX_EPOCH: u64 = 11_644_473_600;
        (filetime_ticks(ft) / WINDOWS_TICK).saturating_sub(SEC_TO_UNIX_EPOCH)
    }

    pub fn filetime_ticks(time: FILETIME) -> u64 {
        (u64::from(time.dwHighDateTime) << 32) | u64::from(time.dwLowDateTime)
    }

    pub fn query_handle_creation(handle: Handle) -> std::io::Result<FILETIME> {
        query_handle_times(handle).map(|(creation, _)| creation)
    }

    pub fn query_handle_times(handle: Handle) -> std::io::Result<(FILETIME, u64)> {
        read_times(handle).map(|(creation, _, execution)| (creation, execution))
    }

    pub(super) fn query_handle_observation(
        handle: Handle,
    ) -> std::io::Result<(FILETIME, u64, Option<u64>)> {
        let (creation, exit, execution) = read_times(handle)?;
        let exit_ticks = filetime_ticks(exit);
        let mut code = STILL_ACTIVE;
        let exited = exit_ticks >= filetime_ticks(creation)
            && exit_ticks > 0
            && unsafe { GetExitCodeProcess(handle, &mut code) } != 0
            && code != STILL_ACTIVE;
        Ok((
            creation,
            execution,
            exited.then(|| exit_ticks.saturating_sub(116_444_736_000_000_000) / 10_000),
        ))
    }

    fn read_times(handle: Handle) -> std::io::Result<(FILETIME, FILETIME, u64)> {
        let [mut creation, mut exit, mut kernel, mut user] = [FILETIME::default(); 4];
        if unsafe { GetProcessTimes(handle, &mut creation, &mut exit, &mut kernel, &mut user) } == 0
        {
            return Err(std::io::Error::last_os_error());
        }
        Ok((
            creation,
            exit,
            filetime_ticks(kernel).saturating_add(filetime_ticks(user)),
        ))
    }

    pub fn query_handle_image_path(handle: Handle) -> Option<String> {
        let mut buf = [0u16; 1024];
        let mut size = buf.len() as u32;
        let ok = unsafe { QueryFullProcessImageNameW(handle, 0, buf.as_mut_ptr(), &mut size) };
        if ok != 0 && size > 0 {
            Some(String::from_utf16_lossy(&buf[..size as usize]))
        } else {
            None
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum ProcessActionOutcome {
    Terminated,
    AlreadyExited,
    AccessDenied,
    Error,
}

#[derive(Debug)]
struct ProcessActionFailure(ProcessActionOutcome, String);

impl From<String> for ProcessActionFailure {
    fn from(message: String) -> Self {
        Self(ProcessActionOutcome::Error, message)
    }
}

impl ProcessActionFailure {
    fn windows(pid: u32, operation: &str, code: u32) -> Self {
        let outcome = match code {
            5 => ProcessActionOutcome::AccessDenied,
            87 if operation == "открыть" => ProcessActionOutcome::AlreadyExited,
            _ => ProcessActionOutcome::Error,
        };
        Self(
            outcome,
            format!("Не удалось {operation} PID {pid} (Win32 {code})"),
        )
    }
}

#[cfg(windows)]
fn open_and_verify_process_target(
    target: &ProcessTargetIdentity,
    desired_access: u32,
    sidecar_pid: Option<u32>,
) -> Result<win_process_ffi::ScopedHandle, ProcessActionFailure> {
    use win_process_ffi::*;

    check_process_not_protected(
        target.pid,
        &target.name,
        target.exe_path.as_deref(),
        sidecar_pid,
    )?;
    let expected = target
        .creation_filetime
        .as_deref()
        .and_then(|value| value.parse::<u64>().ok())
        .filter(|&ticks| ticks > 0)
        .ok_or_else(|| {
            format!(
                "Точное время запуска PID {} недоступно. Обновите список.",
                target.pid
            )
        })?;
    let handle_raw = unsafe {
        OpenProcess(
            desired_access | PROCESS_QUERY_LIMITED_INFORMATION,
            0,
            target.pid,
        )
    };
    if handle_raw.is_null() {
        return Err(ProcessActionFailure::windows(
            target.pid,
            "открыть",
            unsafe { GetLastError() },
        ));
    }
    let handle = ScopedHandle(handle_raw);

    let mut exit_code = 0;
    if unsafe { GetExitCodeProcess(handle.0, &mut exit_code) } == 0 {
        return Err(ProcessActionFailure::windows(
            target.pid,
            "проверить состояние",
            unsafe { GetLastError() },
        ));
    }
    if exit_code != STILL_ACTIVE {
        return Err(ProcessActionFailure(
            ProcessActionOutcome::AlreadyExited,
            format!("Процесс PID {} уже завершился", target.pid),
        ));
    }

    let mut critical = 0;
    if unsafe { IsProcessCritical(handle.0, &mut critical) } == 0 {
        return Err(ProcessActionFailure::windows(
            target.pid,
            "проверить защиту",
            unsafe { GetLastError() },
        ));
    }
    if critical != 0 {
        return Err(format!("Процесс PID {} помечен Windows как критический", target.pid).into());
    }

    let creation = query_handle_creation(handle.0).map_err(|err| {
        format!(
            "Не удалось проверить время запуска PID {}: {err}",
            target.pid
        )
    })?;
    if filetime_ticks(creation) != expected || filetime_to_unix_secs(creation) != target.start_time
    {
        return Err(format!(
            "Идентичность PID {} изменилась (PID был переиспользован ОС)",
            target.pid
        )
        .into());
    }
    let actual_path = query_handle_image_path(handle.0)
        .ok_or_else(|| format!("Не удалось подтвердить путь к образу PID {}", target.pid))?;
    check_process_not_protected(target.pid, &target.name, Some(&actual_path), sidecar_pid)?;
    if normalize_process_stem(&target.name) != normalize_process_stem(&actual_path)
        || target
            .exe_path
            .as_deref()
            .is_some_and(|path| !path.eq_ignore_ascii_case(&actual_path))
    {
        return Err(format!("Идентичность процесса PID {} не совпадает", target.pid).into());
    }
    Ok(handle)
}

#[derive(Clone, Debug)]
struct LiveProcSnap {
    pid: u32,
    ppid: Option<u32>,
    start_time: u64,
    creation_ticks: Option<u64>,
    name: String,
    exe_path: String,
}

fn validate_tree_kill_batch(
    root_target: &ProcessTargetIdentity,
    batch: &[ProcessTargetIdentity],
    snapshot: &[LiveProcSnap],
    self_pid: u32,
    sidecar_pid: Option<u32>,
) -> Result<Vec<ProcessTargetIdentity>, String> {
    if batch.is_empty() {
        return Err("Список процессов для завершения дерева пуст".to_string());
    }
    if root_target.pid == 0 || root_target.pid == 4 || root_target.pid == self_pid {
        return Err("Системный или собственный процесс защищён от завершения дерева".to_string());
    }
    check_process_not_protected(
        root_target.pid,
        &root_target.name,
        root_target.exe_path.as_deref(),
        sidecar_pid,
    )?;

    let mut by_pid: HashMap<u32, &LiveProcSnap> = HashMap::with_capacity(snapshot.len());
    for item in snapshot {
        if item.pid == 0 {
            continue;
        }
        let replace = by_pid
            .get(&item.pid)
            .map(|prev| item.start_time >= prev.start_time)
            .unwrap_or(true);
        if replace {
            by_pid.insert(item.pid, item);
        }
    }

    let Some(live_root) = by_pid.get(&root_target.pid).copied() else {
        return Err(format!(
            "Корневой процесс {} (PID {}) уже завершён",
            root_target.name, root_target.pid
        ));
    };
    if live_root.start_time != root_target.start_time
        || live_root.creation_ticks.is_some_and(|ticks| {
            root_target
                .creation_filetime
                .as_deref()
                .and_then(|value| value.parse().ok())
                != Some(ticks)
        })
        || normalize_process_stem(&live_root.name) != normalize_process_stem(&root_target.name)
    {
        return Err(format!(
            "Идентичность корневого процесса PID {} изменилась — завершение дерева заблокировано",
            root_target.pid
        ));
    }

    // Validate against real PPIDs; the display mode does not participate in mutations.
    let mut pids: Vec<u32> = by_pid.keys().copied().collect();
    pids.sort_unstable();
    let mut tree_parent_of: HashMap<u32, u32> = HashMap::with_capacity(by_pid.len());
    let mut children_of: HashMap<u32, Vec<u32>> = HashMap::new();

    for &pid in &pids {
        let Some(proc_snap) = by_pid.get(&pid) else {
            continue;
        };
        let Some(ppid) = proc_snap.ppid else {
            continue;
        };
        if ppid == 0 || ppid == pid {
            continue;
        }
        let Some(parent_snap) = by_pid.get(&ppid) else {
            continue;
        };
        if parent_snap.start_time != 0
            && proc_snap.start_time != 0
            && parent_snap.start_time > proc_snap.start_time
            || parent_snap
                .creation_ticks
                .zip(proc_snap.creation_ticks)
                .is_some_and(|(parent, child)| parent > child)
        {
            continue;
        }
        let mut creates_cycle = false;
        let mut cursor = Some(ppid);
        let mut steps = 0usize;
        while let Some(curr) = cursor {
            if curr == pid || steps > pids.len() {
                creates_cycle = true;
                break;
            }
            cursor = tree_parent_of.get(&curr).copied();
            steps += 1;
        }
        if creates_cycle {
            continue;
        }
        tree_parent_of.insert(pid, ppid);
        children_of.entry(ppid).or_default().push(pid);
    }

    let mut allowed_subtree_pids: HashSet<u32> = HashSet::new();
    let mut stack = vec![root_target.pid];
    while let Some(curr) = stack.pop() {
        if !allowed_subtree_pids.insert(curr) {
            continue;
        }
        if let Some(live_node) = by_pid.get(&curr) {
            if curr == self_pid {
                return Err("Ветка содержит процесс AURORA — завершение заблокировано".to_string());
            }
            check_process_not_protected(
                live_node.pid,
                &live_node.name,
                Some(live_node.exe_path.as_str()),
                sidecar_pid,
            )?;
        }
        if let Some(kids) = children_of.get(&curr) {
            stack.extend_from_slice(kids);
        }
    }

    let mut seen_pids: HashSet<u32> = HashSet::new();
    let mut verified_targets: Vec<ProcessTargetIdentity> = Vec::with_capacity(batch.len());
    let mut root_included = false;

    for item in batch {
        if !seen_pids.insert(item.pid) {
            continue;
        }
        if item.pid == self_pid {
            return Err("Нельзя завершить AURORA через дерево процессов".to_string());
        }
        check_process_not_protected(item.pid, &item.name, item.exe_path.as_deref(), sidecar_pid)?;
        if item.pid == root_target.pid {
            root_included = true;
        }

        if let Some(live_item) = by_pid.get(&item.pid) {
            if !allowed_subtree_pids.contains(&item.pid) {
                return Err(format!(
                    "Процесс {} (PID {}) не относится к подтверждённой ветке {} — операция заблокирована",
                    item.name, item.pid, root_target.name
                ));
            }
            if live_item.start_time != item.start_time
                || live_item.creation_ticks.is_some_and(|ticks| {
                    item.creation_filetime
                        .as_deref()
                        .and_then(|value| value.parse().ok())
                        != Some(ticks)
                })
                || normalize_process_stem(&live_item.name) != normalize_process_stem(&item.name)
            {
                return Err(format!(
                    "Идентичность процесса PID {} изменилась (PID reuse) — завершение дерева заблокировано",
                    item.pid
                ));
            }
            verified_targets.push(item.clone());
        }
    }

    if !root_included {
        return Err("Подтверждённый список не содержит корневой процесс ветки".to_string());
    }

    Ok(verified_targets)
}

#[derive(Serialize)]
struct ProcessActionEntry {
    pid: u32,
    outcome: ProcessActionOutcome,
    detail: Option<String>,
}

#[derive(Serialize)]
struct ProcessTerminationReport {
    status: &'static str,
    items: Vec<ProcessActionEntry>,
}

impl ProcessTerminationReport {
    fn from_items(items: Vec<ProcessActionEntry>) -> Self {
        let processed = items
            .iter()
            .filter(|item| {
                matches!(
                    item.outcome,
                    ProcessActionOutcome::Terminated | ProcessActionOutcome::AlreadyExited
                )
            })
            .count();
        let status = match processed {
            count if count == items.len() => "complete",
            0 => "failed",
            _ => "partial",
        };
        Self { status, items }
    }
}

#[tauri::command]
async fn kill_process(
    state: State<'_, AppState>,
    target: ProcessTargetIdentity,
    tree: bool,
    targets: Option<Vec<ProcessTargetIdentity>>,
) -> Result<ProcessTerminationReport, String> {
    let sidecar_pid = active_hwmon_sidecar_pid(&state);
    let system = Arc::clone(&state.sys);
    tauri::async_runtime::spawn_blocking(move || {
        kill_process_targets(&system, target, tree, targets, sidecar_pid)
    })
    .await
    .map_err(|err| format!("Ошибка операции завершения процесса: {err}"))?
}

fn kill_process_targets(
    system: &Mutex<System>,
    target: ProcessTargetIdentity,
    tree: bool,
    batch: Option<Vec<ProcessTargetIdentity>>,
    sidecar_pid: Option<u32>,
) -> Result<ProcessTerminationReport, String> {
    check_process_not_protected(
        target.pid,
        &target.name,
        target.exe_path.as_deref(),
        sidecar_pid,
    )?;
    #[cfg(windows)]
    {
        use win_process_ffi::*;
        let mut items = Vec::new();
        let requested = if tree {
            let batch = batch.ok_or("Для завершения ветки нужен подтверждённый список целей")?;
            let mut snapshot: Vec<LiveProcSnap> = {
                let mut sys = system
                    .lock()
                    .map_err(|_| "Системный монитор заблокирован".to_string())?;
                sys.refresh_processes(sysinfo::ProcessesToUpdate::All, true);
                sys.processes()
                    .values()
                    .filter(|p| p.pid().as_u32() != 0)
                    .map(|p| LiveProcSnap {
                        pid: p.pid().as_u32(),
                        ppid: p.parent().map(|pp| pp.as_u32()),
                        start_time: p.start_time(),
                        creation_ticks: None,
                        name: p.name().to_string_lossy().to_string(),
                        exe_path: p
                            .exe()
                            .map(|e| e.to_string_lossy().to_string())
                            .unwrap_or_default(),
                    })
                    .collect()
            };

            let pids: Vec<_> = snapshot.iter().map(|item| item.pid).collect();
            let observed = win_proc_counters::collect(&pids, false, 0);
            for item in &mut snapshot {
                item.creation_ticks = observed
                    .get(&item.pid)
                    .and_then(|entry| entry.creation)
                    .filter(|time| filetime_to_unix_secs(*time) == item.start_time)
                    .map(filetime_ticks);
            }
            let verified = validate_tree_kill_batch(
                &target,
                &batch,
                &snapshot,
                std::process::id(),
                sidecar_pid,
            )?;
            let verified_pids: HashSet<_> = verified.iter().map(|item| item.pid).collect();
            let mut gone = HashSet::new();
            for item in batch {
                if !verified_pids.contains(&item.pid) && gone.insert(item.pid) {
                    items.push(ProcessActionEntry {
                        pid: item.pid,
                        outcome: ProcessActionOutcome::AlreadyExited,
                        detail: None,
                    });
                }
            }
            verified
        } else {
            vec![target]
        };
        let to_entry = |pid, ProcessActionFailure(outcome, message)| ProcessActionEntry {
            pid,
            outcome,
            detail: Some(message),
        };
        let mut handles = Vec::with_capacity(requested.len());
        for item in requested {
            match open_and_verify_process_target(
                &item,
                PROCESS_TERMINATE | 0x0010_0000,
                sidecar_pid,
            ) {
                Ok(handle) => handles.push((item.pid, handle)),
                Err(failure) if failure.0 != ProcessActionOutcome::Error => {
                    items.push(to_entry(item.pid, failure))
                }
                Err(failure) => return Err(failure.1),
            }
        }
        // A denied target blocks the unmodified batch before a termination is attempted.
        if tree
            && items
                .iter()
                .any(|item| item.outcome == ProcessActionOutcome::AccessDenied)
        {
            items.extend(handles.into_iter().map(|(pid, _)| ProcessActionEntry {
                pid,
                outcome: ProcessActionOutcome::Error,
                detail: Some("Операция для ветки остановлена перед изменениями".into()),
            }));
            return Ok(ProcessTerminationReport::from_items(items));
        }

        let mut requested_termination = Vec::new();
        for (pid, handle) in handles {
            if unsafe { TerminateProcess(handle.0, 1) } != 0 {
                requested_termination.push((pid, handle));
                continue;
            }
            let code = unsafe { GetLastError() };
            if unsafe { WaitForSingleObject(handle.0, 0) } == 0 {
                items.push(ProcessActionEntry {
                    pid,
                    outcome: ProcessActionOutcome::AlreadyExited,
                    detail: None,
                });
            } else {
                items.push(to_entry(
                    pid,
                    ProcessActionFailure::windows(pid, "завершить", code),
                ));
            }
        }
        let deadline = Instant::now() + Duration::from_secs(2);
        for (pid, handle) in requested_termination {
            let remaining = deadline
                .saturating_duration_since(Instant::now())
                .as_millis() as u32;
            let entry = if unsafe { WaitForSingleObject(handle.0, remaining) } == 0 {
                ProcessActionEntry {
                    pid,
                    outcome: ProcessActionOutcome::Terminated,
                    detail: None,
                }
            } else {
                ProcessActionEntry {
                    pid,
                    outcome: ProcessActionOutcome::Error,
                    detail: Some("Windows приняла запрос, завершение пока не подтверждено".into()),
                }
            };
            items.push(entry);
        }
        Ok(ProcessTerminationReport::from_items(items))
    }
    #[cfg(not(windows))]
    {
        let _ = (system, target, tree, batch);
        Err("Управление процессами поддерживается только в Windows".into())
    }
}

#[cfg(windows)]
struct ProcessSuspension {
    process: win_process_ffi::ScopedHandle,
    _state: win_process_ffi::ScopedHandle,
}

#[cfg(windows)]
type ProcessSuspensions = HashMap<(u32, String), ProcessSuspension>;
#[cfg(windows)]
static PROCESS_SUSPENSIONS: std::sync::LazyLock<Mutex<ProcessSuspensions>> =
    std::sync::LazyLock::new(|| Mutex::new(HashMap::new()));

#[cfg(windows)]
fn freeze_process(process: win_process_ffi::ScopedHandle) -> Result<ProcessSuspension, String> {
    use std::ffi::c_void;
    use win_process_ffi::*;
    type Create = unsafe extern "system" fn(*mut Handle, u32, *const c_void, Handle, u32) -> i32;
    type Change = unsafe extern "system" fn(Handle, Handle, u32, *mut c_void, usize, u32) -> i32;
    let ntdll_name: Vec<_> = "ntdll.dll\0".encode_utf16().collect();
    let (create, change) = unsafe {
        let module = GetModuleHandleW(ntdll_name.as_ptr());
        if module.is_null() {
            return Err("Системный модуль управления процессами недоступен".into());
        }
        let create = GetProcAddress(module, c"NtCreateProcessStateChange".as_ptr().cast());
        let change = GetProcAddress(module, c"NtChangeProcessState".as_ptr().cast());
        if create.is_null() || change.is_null() {
            return Err("Для безопасной приостановки требуется Windows 11 с поддержкой Process State Change".into());
        }
        (
            std::mem::transmute::<*mut c_void, Create>(create),
            std::mem::transmute::<*mut c_void, Change>(change),
        )
    };
    let mut raw = std::ptr::null_mut();
    let status = unsafe { create(&mut raw, 1, std::ptr::null(), process.0, 0) };
    if status < 0 || raw.is_null() {
        return Err(format!(
            "Не удалось создать состояние процесса (NTSTATUS 0x{:08X})",
            status as u32
        ));
    }
    let state = ScopedHandle(raw);
    let status = unsafe { change(state.0, process.0, 0, std::ptr::null_mut(), 0, 0) };
    if status < 0 {
        return Err(format!(
            "Не удалось приостановить процесс (NTSTATUS 0x{:08X})",
            status as u32
        ));
    }
    Ok(ProcessSuspension {
        process,
        _state: state,
    })
}

#[tauri::command]
fn suspend_process(
    state: State<'_, AppState>,
    target: ProcessTargetIdentity,
    suspend: bool,
) -> Result<(), String> {
    let sidecar_pid = active_hwmon_sidecar_pid(&state);
    check_process_not_protected(
        target.pid,
        &target.name,
        target.exe_path.as_deref(),
        sidecar_pid,
    )?;
    #[cfg(windows)]
    {
        let creation = target
            .creation_filetime
            .clone()
            .ok_or("Точное время запуска недоступно")?;
        let key = (target.pid, creation);
        let mut leases = PROCESS_SUSPENSIONS
            .lock()
            .map_err(|_| "Состояние приостановки недоступно")?;
        if suspend {
            if leases.contains_key(&key) {
                return Ok(());
            }
            let handle = open_and_verify_process_target(
                &target,
                win_process_ffi::PROCESS_SUSPEND_RESUME | 0x0200 | 0x0010_0000,
                sidecar_pid,
            )
            .map_err(|failure| failure.1)?;
            leases.insert(key, freeze_process(handle)?);
        } else {
            // Closing our kernel state object drops only our own outstanding freeze.
            leases.remove(&key);
        }
        Ok(())
    }
    #[cfg(not(windows))]
    {
        let _ = suspend;
        Err("Приостановка процессов поддерживается только в Windows".into())
    }
}

#[tauri::command]
fn resume_process(state: State<'_, AppState>, target: ProcessTargetIdentity) -> Result<(), String> {
    suspend_process(state, target, false)
}

fn tcp_state_name(state: u32) -> &'static str {
    match state {
        1 => "CLOSED",
        2 => "LISTEN",
        3 => "SYN_SENT",
        4 => "SYN_RCVD",
        5 => "ESTABLISHED",
        6 => "FIN_WAIT1",
        7 => "FIN_WAIT2",
        8 => "CLOSE_WAIT",
        9 => "CLOSING",
        10 => "LAST_ACK",
        11 => "TIME_WAIT",
        12 => "DELETE_TCB",
        _ => "UNKNOWN",
    }
}

fn read_u32(buf: &[u8], offset: usize) -> Option<u32> {
    let bytes: [u8; 4] = buf.get(offset..offset + 4)?.try_into().ok()?;
    Some(u32::from_le_bytes(bytes))
}

fn port_from_net_dword(value: u32) -> u16 {
    let low = (value & 0xFF) as u16;
    let high = ((value >> 8) & 0xFF) as u16;
    (low << 8) | high
}

fn ipv4_from_dword(addr: u32) -> String {
    format!(
        "{}.{}.{}.{}",
        addr & 0xFF,
        (addr >> 8) & 0xFF,
        (addr >> 16) & 0xFF,
        (addr >> 24) & 0xFF
    )
}

fn format_socket(ip: &str, port: u16, ipv6: bool) -> String {
    let unspecified = (!ipv6 && ip == "0.0.0.0" && port == 0) || (ipv6 && ip == "::" && port == 0);
    if unspecified {
        return "*:*".to_string();
    }
    if ipv6 {
        format!("[{}]:{}", ip, port)
    } else {
        format!("{}:{}", ip, port)
    }
}

#[cfg(target_os = "windows")]
fn query_iphlp_table(mut call: impl FnMut(*mut u8, *mut u32) -> u32) -> Result<Vec<u8>, String> {
    const ERROR_INSUFFICIENT_BUFFER: u32 = 122;
    let mut size = 0u32;
    let first = call(std::ptr::null_mut(), &mut size);
    if first == 0 || size == 0 {
        return Ok(Vec::new());
    }
    if first != ERROR_INSUFFICIENT_BUFFER {
        return Err(format!("Таблица сокетов недоступна (код {})", first));
    }

    for _ in 0..4 {
        let mut buffer = vec![0u8; size as usize];
        let mut needed = size;
        let code = call(buffer.as_mut_ptr(), &mut needed);
        if code == 0 {
            return Ok(buffer);
        }
        if code == ERROR_INSUFFICIENT_BUFFER && needed > size {
            size = needed;
            continue;
        }
        return Err(format!(
            "Не удалось прочитать таблицу сокетов (код {})",
            code
        ));
    }
    Err("Не удалось выделить буфер таблицы сокетов".to_string())
}

#[cfg(target_os = "windows")]
fn collect_socket_rows() -> Result<Vec<(String, String, String, String, u32)>, String> {
    #[link(name = "iphlpapi")]
    unsafe extern "system" {
        fn GetExtendedTcpTable(
            table: *mut u8,
            size: *mut u32,
            order: i32,
            family: u32,
            table_class: i32,
            reserved: u32,
        ) -> u32;
        fn GetExtendedUdpTable(
            table: *mut u8,
            size: *mut u32,
            order: i32,
            family: u32,
            table_class: i32,
            reserved: u32,
        ) -> u32;
    }

    const AF_INET: u32 = 2;
    const AF_INET6: u32 = 23;
    const TCP_TABLE_OWNER_PID_ALL: i32 = 5;
    const UDP_TABLE_OWNER_PID: i32 = 1;

    let mut rows = Vec::new();

    let tcp4 = query_iphlp_table(|ptr, size| unsafe {
        GetExtendedTcpTable(ptr, size, 1, AF_INET, TCP_TABLE_OWNER_PID_ALL, 0)
    })?;
    if tcp4.len() >= 4 {
        let count = read_u32(&tcp4, 0).unwrap_or(0) as usize;
        for index in 0..count {
            let offset = 4 + index * 24;
            let Some(state) = read_u32(&tcp4, offset) else {
                break;
            };
            let Some(local_addr) = read_u32(&tcp4, offset + 4) else {
                break;
            };
            let Some(local_port) = read_u32(&tcp4, offset + 8) else {
                break;
            };
            let Some(remote_addr) = read_u32(&tcp4, offset + 12) else {
                break;
            };
            let Some(remote_port) = read_u32(&tcp4, offset + 16) else {
                break;
            };
            let Some(pid) = read_u32(&tcp4, offset + 20) else {
                break;
            };
            let local_ip = ipv4_from_dword(local_addr);
            let remote_ip = ipv4_from_dword(remote_addr);
            rows.push((
                "TCP".to_string(),
                format_socket(&local_ip, port_from_net_dword(local_port), false),
                format_socket(&remote_ip, port_from_net_dword(remote_port), false),
                tcp_state_name(state).to_string(),
                pid,
            ));
        }
    }

    let tcp6 = query_iphlp_table(|ptr, size| unsafe {
        GetExtendedTcpTable(ptr, size, 1, AF_INET6, TCP_TABLE_OWNER_PID_ALL, 0)
    })?;
    if tcp6.len() >= 4 {
        let count = read_u32(&tcp6, 0).unwrap_or(0) as usize;
        for index in 0..count {
            let offset = 4 + index * 56;
            if offset + 56 > tcp6.len() {
                break;
            }
            let local_raw: [u8; 16] = tcp6[offset..offset + 16].try_into().unwrap_or([0; 16]);
            let remote_raw: [u8; 16] = tcp6[offset + 24..offset + 40].try_into().unwrap_or([0; 16]);
            let local_port = read_u32(&tcp6, offset + 20).unwrap_or(0);
            let remote_port = read_u32(&tcp6, offset + 44).unwrap_or(0);
            let state = read_u32(&tcp6, offset + 48).unwrap_or(0);
            let pid = read_u32(&tcp6, offset + 52).unwrap_or(0);
            let local_ip = std::net::Ipv6Addr::from(local_raw).to_string();
            let remote_ip = std::net::Ipv6Addr::from(remote_raw).to_string();
            rows.push((
                "TCP".to_string(),
                format_socket(&local_ip, port_from_net_dword(local_port), true),
                format_socket(&remote_ip, port_from_net_dword(remote_port), true),
                tcp_state_name(state).to_string(),
                pid,
            ));
        }
    }

    let udp4 = query_iphlp_table(|ptr, size| unsafe {
        GetExtendedUdpTable(ptr, size, 1, AF_INET, UDP_TABLE_OWNER_PID, 0)
    })?;
    if udp4.len() >= 4 {
        let count = read_u32(&udp4, 0).unwrap_or(0) as usize;
        for index in 0..count {
            let offset = 4 + index * 12;
            let Some(local_addr) = read_u32(&udp4, offset) else {
                break;
            };
            let Some(local_port) = read_u32(&udp4, offset + 4) else {
                break;
            };
            let Some(pid) = read_u32(&udp4, offset + 8) else {
                break;
            };
            rows.push((
                "UDP".to_string(),
                format_socket(
                    &ipv4_from_dword(local_addr),
                    port_from_net_dword(local_port),
                    false,
                ),
                "*:*".to_string(),
                "—".to_string(),
                pid,
            ));
        }
    }

    let udp6 = query_iphlp_table(|ptr, size| unsafe {
        GetExtendedUdpTable(ptr, size, 1, AF_INET6, UDP_TABLE_OWNER_PID, 0)
    })?;
    if udp6.len() >= 4 {
        let count = read_u32(&udp6, 0).unwrap_or(0) as usize;
        for index in 0..count {
            let offset = 4 + index * 28;
            if offset + 28 > udp6.len() {
                break;
            }
            let local_raw: [u8; 16] = udp6[offset..offset + 16].try_into().unwrap_or([0; 16]);
            let local_port = read_u32(&udp6, offset + 20).unwrap_or(0);
            let pid = read_u32(&udp6, offset + 24).unwrap_or(0);
            rows.push((
                "UDP".to_string(),
                format_socket(
                    &std::net::Ipv6Addr::from(local_raw).to_string(),
                    port_from_net_dword(local_port),
                    true,
                ),
                "*:*".to_string(),
                "—".to_string(),
                pid,
            ));
        }
    }

    Ok(rows)
}

#[cfg(not(target_os = "windows"))]
fn collect_socket_rows() -> Result<Vec<(String, String, String, String, u32)>, String> {
    Err("Таблица сокетов доступна только в Windows".to_string())
}

#[tauri::command]
fn start_drop_session(state: State<'_, AppState>) -> Result<drop_server::DropSessionInfo, String> {
    state.drop_hub.start()
}

#[tauri::command]
fn stop_drop_session(state: State<'_, AppState>) -> Result<(), String> {
    state.drop_hub.stop()
}

#[tauri::command]
fn get_drop_session(state: State<'_, AppState>) -> Result<drop_server::DropSessionInfo, String> {
    Ok(state.drop_hub.session())
}

#[tauri::command]
fn get_drop_history(
    state: State<'_, AppState>,
) -> Result<Vec<drop_server::DroppedFileItem>, String> {
    Ok(state.drop_hub.history())
}

#[tauri::command]
fn get_drop_texts(state: State<'_, AppState>) -> Result<Vec<drop_server::DropTextItem>, String> {
    Ok(state.drop_hub.texts())
}

#[tauri::command]
fn open_drop_folder(state: State<'_, AppState>) -> Result<(), String> {
    state.drop_hub.open_folder()
}

#[tauri::command]
fn get_settings() -> Result<settings::NexusSettings, String> {
    settings::get_settings()
}

#[tauri::command]
fn save_settings(settings: settings::NexusSettings) -> Result<(), String> {
    settings::save_settings(settings)
}

#[tauri::command]
fn get_windows_autostart() -> Result<settings::AutostartStatus, String> {
    settings::get_windows_autostart()
}

#[tauri::command]
fn set_windows_autostart(enabled: bool) -> Result<settings::AutostartStatus, String> {
    settings::set_windows_autostart(enabled)
}

#[tauri::command]
fn get_event_log() -> Result<Vec<settings::NexusEvent>, String> {
    settings::get_event_log()
}

#[tauri::command]
fn clear_event_log() -> Result<(), String> {
    settings::clear_event_log()
}

#[tauri::command]
fn get_telemetry_history(
    state: State<'_, AppState>,
    minutes: u32,
) -> Vec<telemetry::TelemetrySnapshot> {
    telemetry::history_since(&state.history_buffer, minutes)
}

#[tauri::command]
fn get_diagnostics_verdict(
    state: State<'_, AppState>,
    minutes: u32,
) -> telemetry::DiagnosticsReport {
    telemetry::diagnose(&state.history_buffer, minutes)
}

#[tauri::command]
fn export_telemetry_csv(state: State<'_, AppState>) -> Result<String, String> {
    telemetry::export_csv(&state.history_buffer)
}

#[cfg(target_os = "windows")]
fn query_pid_name_and_exe(pid: u32) -> Option<(String, String)> {
    if pid == 0 {
        return Some(("System Idle Process".to_string(), String::new()));
    }
    if pid == 4 {
        return Some(("System".to_string(), String::new()));
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn OpenProcess(
            desired_access: u32,
            inherit_handle: i32,
            process_id: u32,
        ) -> *mut std::ffi::c_void;
        fn CloseHandle(handle: *mut std::ffi::c_void) -> i32;
        fn QueryFullProcessImageNameW(
            process: *mut std::ffi::c_void,
            flags: u32,
            exe_name: *mut u16,
            size: *mut u32,
        ) -> i32;
    }

    const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if handle.is_null() {
            return None;
        }
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(handle, 0, buf.as_mut_ptr(), &mut len);
        CloseHandle(handle);
        if ok == 0 || len == 0 {
            return None;
        }
        let exe_path = String::from_utf16_lossy(&buf[..len as usize]);
        let name = Path::new(&exe_path)
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| exe_path.clone());
        Some((name, exe_path))
    }
}

#[cfg(not(target_os = "windows"))]
fn query_pid_name_and_exe(_pid: u32) -> Option<(String, String)> {
    None
}

#[tauri::command]
async fn get_network_connections(
    state: State<'_, AppState>,
) -> Result<Vec<NetworkConnection>, String> {
    let pid_cache_arc = Arc::clone(&state.pid_cache);
    let sys_arc = Arc::clone(&state.sys);
    let icon_cache_arc = Arc::clone(&state.icon_cache);

    tauri::async_runtime::spawn_blocking(move || {
        let sockets = collect_socket_rows()?;

        // Читаем кэш PID -> (Name, ExePath) без вызова sys.refresh_processes(),
        // чтобы не сбрасывать дельты CPU% и Disk I/O для диспетчера процессов.
        let mut names: HashMap<u32, (String, String)> = pid_cache_arc
            .lock()
            .map(|guard| guard.clone())
            .unwrap_or_default();

        if let Ok(sys) = sys_arc.lock() {
            for process in sys.processes().values() {
                let pid = process.pid().as_u32();
                names.entry(pid).or_insert_with(|| {
                    (
                        process.name().to_string_lossy().to_string(),
                        process
                            .exe()
                            .map(|path| path.to_string_lossy().to_string())
                            .unwrap_or_default(),
                    )
                });
            }
        }

        let mut newly_resolved: Vec<(u32, (String, String))> = Vec::new();
        for (_protocol, _local_addr, _remote_addr, _socket_state, pid) in &sockets {
            if !names.contains_key(pid) {
                if let Some(resolved) = query_pid_name_and_exe(*pid) {
                    names.insert(*pid, resolved.clone());
                    newly_resolved.push((*pid, resolved));
                }
            }
        }

        if !newly_resolved.is_empty() {
            if let Ok(mut pid_guard) = pid_cache_arc.lock() {
                for (pid, info) in newly_resolved {
                    pid_guard.insert(pid, info);
                }
            }
        }

        let mut icon_memo: HashMap<String, Option<String>> = HashMap::new();
        let mut connections = Vec::with_capacity(sockets.len());
        for (protocol, local_addr, remote_addr, socket_state, pid) in sockets {
            let (process_name, exe_path) = names
                .get(&pid)
                .cloned()
                .unwrap_or_else(|| ("Неизвестно".to_string(), String::new()));
            let icon_base64 = if exe_path.is_empty() {
                None
            } else {
                icon_memo
                    .entry(exe_path.clone())
                    .or_insert_with(|| cached_process_icon(&icon_cache_arc, &exe_path))
                    .clone()
            };
            connections.push(NetworkConnection {
                protocol,
                local_addr,
                remote_addr,
                state: socket_state,
                pid,
                process_name,
                icon_base64,
            });
        }

        Ok(connections)
    })
    .await
    .map_err(|e| format!("Ошибка потока чтения сетевых подключений: {e}"))?
}

fn hwnd_to_isize<T: Copy>(hwnd: T) -> isize {
    assert_eq!(std::mem::size_of::<T>(), std::mem::size_of::<isize>());
    unsafe { std::mem::transmute_copy(&hwnd) }
}

#[cfg(target_os = "windows")]
fn apply_dwm_rounded_corners(hwnd: isize) {
    #[link(name = "dwmapi")]
    unsafe extern "system" {
        fn DwmSetWindowAttribute(hwnd: isize, attribute: u32, value: *const u32, size: u32) -> i32;
    }

    const DWMWA_WINDOW_CORNER_PREFERENCE: u32 = 33;
    const DWMWCP_ROUND: u32 = 2;
    let preference = DWMWCP_ROUND;
    unsafe {
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            &preference,
            std::mem::size_of::<u32>() as u32,
        );
    }
}

#[cfg(not(target_os = "windows"))]
fn apply_dwm_rounded_corners(_hwnd: isize) {}

fn start_background_services(
    sys: Arc<Mutex<System>>,
    networks: Arc<Mutex<Networks>>,
    networks_last_refresh: Arc<Mutex<Option<Instant>>>,
    disk_space: Arc<Mutex<(u64, u64)>>,
    hw_telemetry: Arc<Mutex<Option<HardwareTelemetry>>>,
    hw_sidecar_child: Arc<Mutex<Option<Child>>>,
    hwmon_watchdog: Arc<Mutex<HwmonWatchdogState>>,
) {
    start_hwmon_watchdog(
        Arc::clone(&hw_telemetry),
        Arc::clone(&hw_sidecar_child),
        Arc::clone(&hwmon_watchdog),
    );
    let wd_for_bg = Arc::clone(&hwmon_watchdog);
    std::thread::spawn(move || {
        let _ = spawn_hwmon_sidecar(
            hw_telemetry,
            Arc::clone(&hw_sidecar_child),
            hwmon_watchdog,
            0,
        );
        if let Ok(mut guard) = sys.lock() {
            guard.refresh_cpu_usage();
        }
        std::thread::sleep(Duration::from_millis(180));
        if let Ok(mut guard) = sys.lock() {
            guard.refresh_cpu_usage();
            guard.refresh_memory();
        }
        if let Ok(mut guard) = networks.lock() {
            guard.refresh(true);
            if let Ok(mut ts) = networks_last_refresh.lock() {
                *ts = Some(Instant::now());
            }
        }
        loop {
            if wd_for_bg
                .lock()
                .map(|wd| wd.shutdown_requested)
                .unwrap_or(false)
            {
                break;
            }
            let disks = Disks::new_with_refreshed_list();
            let sample = system_drive_space_gb(&disks);
            if let Ok(mut slot) = disk_space.lock() {
                *slot = sample;
            }
            for _ in 0..8 {
                if wd_for_bg
                    .lock()
                    .map(|wd| wd.shutdown_requested)
                    .unwrap_or(false)
                {
                    return;
                }
                std::thread::sleep(Duration::from_secs(1));
            }
        }
    });
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    settings::init_settings();
    let startup_settings = settings::load_settings();
    let start_in_tray = settings::should_start_in_tray(
        startup_settings.start_minimized,
        std::env::args_os().skip(1),
    );

    let sys = Arc::new(Mutex::new(System::new()));
    let networks = Arc::new(Mutex::new(Networks::new()));
    let networks_last_refresh = Arc::new(Mutex::new(None));
    let disk_space = Arc::new(Mutex::new((0u64, 0u64)));
    let hw_telemetry = Arc::new(Mutex::new(None));
    let hw_sidecar_child = Arc::new(Mutex::new(None));
    let hwmon_watchdog = Arc::new(Mutex::new(HwmonWatchdogState::default()));
    let storage_scanner = Arc::new(StorageScanCoordinator::new());
    let power_timer = Arc::new(power_manager::PowerTimerManager::new());
    let net_optimizer = Arc::new(net_optimizer::NetworkOptimizerManager::new());
    let history_buffer = Arc::new(RwLock::new(VecDeque::new()));
    telemetry::start_sampler(
        Arc::clone(&hw_telemetry),
        Arc::clone(&hwmon_watchdog),
        Arc::clone(&hw_sidecar_child),
        Arc::clone(&history_buffer),
    );

    start_background_services(
        Arc::clone(&sys),
        Arc::clone(&networks),
        Arc::clone(&networks_last_refresh),
        Arc::clone(&disk_space),
        Arc::clone(&hw_telemetry),
        Arc::clone(&hw_sidecar_child),
        Arc::clone(&hwmon_watchdog),
    );

    tauri::Builder::default()
        .manage(aurora_core::CoreState(Arc::new(
            aurora_core::operations::Core::new(profile::file("core-history.json").ok()),
        )))
        .manage(Arc::new(app_manager::Apps::default()))
        .manage(storage_intelligence::StorageTools::default())
        .manage(toolbox::Toolbox::default())
        .manage(Arc::new(network_intelligence::NetworkResults::default()))
        .manage(Arc::new(system_diagnostics::Diagnostics::default()))
        .manage(Arc::new(system_diagnostics::engine::Engine::default()))
        .manage(ShowMainOnReady(AtomicBool::new(!start_in_tray)))
        .manage(AppState {
            sys,
            networks,
            networks_last_refresh,
            disk_space,
            process_io_sample: Arc::new(Mutex::new(process_io::History::default())),
            process_intelligence: Arc::new(process_intelligence::ProcessIntelligence::default()),
            pid_cache: Arc::new(Mutex::new(HashMap::new())),
            hw_telemetry,
            hw_sidecar_child,
            hwmon_watchdog,
            storage_scanner,
            power_timer,
            net_optimizer,
            icon_cache: Arc::new(Mutex::new(ProcessIconCache::default())),
            drop_hub: Arc::new(drop_server::DropHub::new()),
            tray_ping_item: Mutex::new(None),
            history_buffer,
            gpu_pdh: Arc::new(Mutex::new(gpu_fallback::GpuPdhSampler::new())),
            net_monitor: Arc::new(Mutex::new(net_monitor::NetworkMonitorState::new())),
        })
        .setup(|app| {
            #[cfg(windows)]
            app.manage(Arc::new(services_manager::Services::default()));
            #[cfg(windows)]
            app.manage(Arc::new(cleanup_center::Plans::default()));
            #[cfg(target_os = "windows")]
            if let Some(window) = app.get_webview_window("main")
                && let Ok(hwnd) = window.hwnd()
            {
                apply_dwm_rounded_corners(hwnd_to_isize(hwnd));
            }

            let ping_item =
                tauri::menu::MenuItem::with_id(app, "ping", "Ping: —", false, None::<&str>)?;
            let title_item =
                tauri::menu::MenuItem::with_id(app, "title", "AURORA", false, None::<&str>)?;
            let show_item =
                tauri::menu::MenuItem::with_id(app, "show", "Открыть AURORA", true, None::<&str>)?;
            let quit_item =
                tauri::menu::MenuItem::with_id(app, "quit", "Выход", true, None::<&str>)?;
            let menu = tauri::menu::Menu::with_items(
                app,
                &[&title_item, &ping_item, &show_item, &quit_item],
            )?;
            if let Some(state) = app.try_state::<AppState>() {
                if let Ok(mut slot) = state.tray_ping_item.lock() {
                    *slot = Some(ping_item);
                }
            }
            if let Some(icon) = app.default_window_icon() {
                let _tray = tauri::tray::TrayIconBuilder::with_id("nexus")
                    .icon(icon.clone())
                    .tooltip("AURORA")
                    .menu(&menu)
                    .show_menu_on_left_click(false)
                    .on_menu_event(|app, event| match event.id.as_ref() {
                        "show" => reveal_main_window(app),
                        "quit" => {
                            cleanup_app_resources(app);
                            app.exit(0);
                        }
                        _ => {}
                    })
                    .on_tray_icon_event(|tray, event| match event {
                        tauri::tray::TrayIconEvent::Click {
                            button: tauri::tray::MouseButton::Left,
                            button_state: tauri::tray::MouseButtonState::Up,
                            position,
                            ..
                        } => toggle_tray_hud(tray.app_handle(), position.x, position.y),
                        tauri::tray::TrayIconEvent::DoubleClick {
                            button: tauri::tray::MouseButton::Left,
                            ..
                        } => reveal_main_window(tray.app_handle()),
                        _ => {}
                    })
                    .build(app)?;
            }
            Ok(())
        })
        .on_window_event(move |window, event| match event {
            tauri::WindowEvent::CloseRequested { api, .. } => {
                api.prevent_close();
                if window.label() == "main" {
                    if let Some(hud) = window.app_handle().get_webview_window("tray_hud") {
                        let _ = set_tray_hud_visibility(&hud, false);
                    }
                }
                if window.hide().is_ok() && window.label() == "main" {
                    let _ = window.emit_to("main", "aurora-window-visibility", false);
                }
            }
            tauri::WindowEvent::Destroyed => {
                if window.label() == "main" {
                    cleanup_app_resources(window.app_handle());
                    window.app_handle().exit(0);
                }
            }
            _ => {}
        })
        .invoke_handler(tauri::generate_handler![
            main_window_ready,
            #[cfg(windows)]
            services_manager::services_cached,
            #[cfg(windows)]
            services_manager::services_inventory,
            #[cfg(windows)]
            services_manager::services_details,
            #[cfg(windows)]
            services_manager::services_process,
            #[cfg(windows)]
            services_manager::services_task,
            #[cfg(windows)]
            services_manager::services_file_inspector,
            #[cfg(windows)]
            services_manager::services_snapshots,
            #[cfg(windows)]
            services_manager::services_compare,
            #[cfg(windows)]
            services_manager::services_snapshot_delete,
            #[cfg(windows)]
            services_manager::services_links,
            app_manager::apps_inventory,
            app_manager::apps_cached,
            app_manager::apps_icons,
            #[cfg(windows)]
            app_manager::apps_details,
            #[cfg(windows)]
            app_manager::apps_activity,
            #[cfg(windows)]
            app_manager::apps_startup,
            #[cfg(windows)]
            app_manager::apps_size,
            #[cfg(windows)]
            app_manager::apps_security,
            #[cfg(windows)]
            app_manager::apps_open,
            app_manager::apps_snapshot_list,
            app_manager::apps_snapshot_save,
            app_manager::apps_snapshot_delete,
            app_manager::apps_snapshot_compare,
            app_manager::apps_export,
            aurora_core::core_operations,
            aurora_core::core_cancel_operation,
            aurora_core::core_history,
            aurora_core::core_history_clear,
            aurora_core::core_history_preferences,
            aurora_core::core_export,
            aurora_core::core_change_polling_rate,
            aurora_core::core_rollback_preview,
            aurora_core::core_rollback_apply,
            get_system_metrics,
            get_power_timer_state,
            schedule_power_timer,
            cancel_power_timer,
            schedule_shutdown,
            cancel_shutdown,
            system_power_action,
            get_startup_items,
            startup::get_startup_visuals,
            toggle_startup_item,
            remove_startup_entry,
            open_item_location,
            get_available_drives,
            scan_storage,
            scan_drive_storage,
            storage_intelligence::insights::storage_insights_page,
            storage_intelligence::insights::storage_insights_recheck,
            storage_intelligence::insights::storage_insights_export,
            storage_intelligence::storage_find_duplicates,
            storage_intelligence::file_commands::storage_compare_pick,
            storage_intelligence::file_commands::storage_file_details,
            storage_intelligence::file_commands::storage_details_export,
            storage_intelligence::file_commands::storage_file_compare,
            storage_intelligence::file_commands::storage_compare_export,
            storage_intelligence::file_commands::storage_zip_inspect,
            storage_intelligence::file_commands::storage_zip_page,
            storage_intelligence::file_commands::storage_zip_export,
            storage_intelligence::image_commands::storage_similar_search,
            storage_intelligence::image_commands::storage_similar_summary,
            storage_intelligence::image_commands::storage_similar_page,
            storage_intelligence::image_commands::storage_similar_members,
            storage_intelligence::image_commands::storage_image_preview,
            storage_intelligence::image_commands::storage_image_metadata,
            storage_intelligence::image_commands::storage_metadata_export,
            storage_intelligence::storage_duplicate_summary,
            storage_intelligence::storage_duplicate_page,
            storage_intelligence::storage_duplicate_members,
            storage_intelligence::storage_hash_files,
            storage_intelligence::storage_preview_png,
            storage_intelligence::storage_export_results,
            get_storage_directory,
            locate_storage_file,
            cancel_storage_scan,
            get_hardware_telemetry,
            get_hwmon_status,
            restart_hwmon,
            is_elevated_admin,
            restart_as_admin,
            app_exit,
            hide_to_tray,
            restore_from_tray,
            hide_tray_hud,
            flush_dns,
            probe_game_routes,
            get_network_optimizer_status,
            get_packet_priority,
            set_packet_priority,
            tune_ethernet_adapter,
            get_ethernet_tuned,
            set_ethernet_tuned,
            #[cfg(windows)]
            cleanup_center::scan_cleanup_targets,
            #[cfg(windows)]
            cleanup_center::execute_cleanup,
            #[cfg(windows)]
            cleanup_center::cleanup_page,
            #[cfg(windows)]
            cleanup_center::cleanup_inspect_file,
            #[cfg(windows)]
            cleanup_center::inspectors::cleanup_inventory,
            #[cfg(windows)]
            cleanup_center::inspectors::cleanup_leftovers,
            #[cfg(windows)]
            cleanup_center::inspectors::cleanup_component,
            #[cfg(windows)]
            cleanup_center::inspectors::cleanup_windows,
            get_process_list,
            process_intelligence::process_history,
            process_intelligence::process_overview,
            process_intelligence::process_compare,
            process_intelligence::process_group_summary,
            process_intelligence::process_recordings,
            process_intelligence::process_record,
            process_intelligence::process_record_stop,
            process_intelligence::process_record_manage,
            process_intelligence::export::process_measurements_export,
            get_process_icons,
            get_process_details,
            get_process_labels,
            kill_process,
            suspend_process,
            resume_process,
            get_network_telemetry,
            probe_network_health,
            get_network_connections,
            network_intelligence::network_inspect,
            network_intelligence::network_export,
            system_diagnostics::system_diagnostics_cached,
            system_diagnostics::system_diagnostics_scan,
            system_diagnostics::system_diagnostics_drivers,
            system_diagnostics::system_diagnostics_driver_ids,
            system_diagnostics::system_diagnostics_device_manager,
            system_diagnostics::system_diagnostics_export,
            system_diagnostics::engine::unified_registry,
            system_diagnostics::engine::unified_scan,
            system_diagnostics::engine::unified_latest,
            system_diagnostics::engine::unified_snapshot_list,
            system_diagnostics::engine::unified_snapshot_get,
            system_diagnostics::engine::unified_snapshot_save,
            system_diagnostics::engine::unified_snapshot_delete,
            system_diagnostics::engine::unified_snapshot_retention,
            system_diagnostics::engine::unified_compare,
            system_diagnostics::engine::unified_preset,
            system_diagnostics::engine::unified_export,
            start_drop_session,
            stop_drop_session,
            get_drop_session,
            get_drop_history,
            get_drop_texts,
            open_drop_folder,
            get_settings,
            save_settings,
            get_windows_autostart,
            set_windows_autostart,
            get_event_log,
            clear_event_log,
            get_telemetry_history,
            get_diagnostics_verdict,
            export_telemetry_csv,
            get_disk_health_info,
            get_stability_progress,
            run_stability_probe,
            benchmark_dns,
            scripts::get_user_scripts,
            scripts::save_user_script,
            scripts::delete_user_script,
            scripts::run_user_script,
            scripts::run_user_script_details,
            archive::archive_get_capabilities,
            archive::archive_get_progress,
            archive::archive_cancel,
            archive::archive_inspect_paths,
            toolbox::toolbox_qr,
            toolbox::toolbox_text_diff,
            toolbox::toolbox_export,
            toolbox::toolbox_hash_pick,
            toolbox::toolbox_hash_clear,
            toolbox::toolbox_hash_file,
            toolbox::toolbox_hash_text,
            archive::archive_pick_files,
            archive::archive_pick_folder,
            archive::archive_create
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}

#[cfg(test)]
mod tests {
    async fn execute_drive_storage_scan_test(
        coordinator: Arc<StorageScanCoordinator>,
        path: String,
        profile: bool,
    ) -> Result<ScanResult, String> {
        let folder = tempfile::tempdir().map_err(|err| err.to_string())?;
        let core = Arc::new(aurora_core::operations::Core::new(Some(
            folder.path().join("history.json"),
        )));
        core.run(CoreKind::StorageScan, true, Arc::new(|| {}), |job| {
            execute_drive_storage_scan(coordinator, path, profile, job)
        })
        .map_err(CoreFailure::old_message)
    }

    #[test]
    #[cfg(windows)]
    fn native_suspension_is_released_when_its_state_handle_closes() {
        use std::os::windows::process::CommandExt;
        let child = windows_host::system_command("powershell")
            .args([
                "-NoProfile",
                "-Command",
                "Start-Sleep -Milliseconds 1100; exit 0",
            ])
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .unwrap();
        let mut child = ChildCleanupGuard(Some(child));
        let pid = child.0.as_ref().unwrap().id();
        let handle = unsafe {
            win_process_ffi::OpenProcess(
                win_process_ffi::PROCESS_QUERY_LIMITED_INFORMATION
                    | win_process_ffi::PROCESS_SUSPEND_RESUME
                    | 0x0200
                    | 0x0010_0000,
                0,
                pid,
            )
        };
        assert!(!handle.is_null());
        let frozen = freeze_process(win_process_ffi::ScopedHandle(handle)).unwrap();
        std::thread::sleep(Duration::from_millis(1450));
        assert!(child.0.as_mut().unwrap().try_wait().unwrap().is_none());
        drop(frozen);
        let deadline = Instant::now() + Duration::from_secs(7);
        let status = loop {
            if let Some(status) = child.0.as_mut().unwrap().try_wait().unwrap() {
                break status;
            }
            assert!(Instant::now() < deadline, "test process did not resume");
            std::thread::sleep(Duration::from_millis(25));
        };
        assert!(status.success());
    }

    use super::*;

    #[test]
    fn sidecar_path_resolves_to_clean_absolute_file() {
        let resolved =
            find_hwmon_sidecar_exe().expect("bundled hwmon/aurora-hwmon.exe should be found");
        println!("Resolved sidecar path: {:?}", resolved);
        assert!(resolved.is_absolute(), "Sidecar path must be absolute");
        assert!(
            resolved.is_file(),
            "Resolved sidecar path must point to a file"
        );
        let text = resolved.to_string_lossy();
        assert!(
            !text.starts_with(r"\\?\"),
            "Path should not have verbatim UNC prefix"
        );
        let parent = resolved
            .parent()
            .expect("Sidecar must have parent directory");
        assert!(
            parent.is_dir(),
            "Sidecar parent must be an existing directory"
        );
    }

    #[test]
    fn storage_temp_fallback_includes_nvme_smart_temperatures() {
        let mock_lhm = vec![StorageTempItem {
            name: "Samsung SSD 980 PRO".to_string(),
            temp_c: Some(88.0),
            ..Default::default()
        }];
        let mock_smart = vec![storage_smart::SmartDiskMetrics {
            nvme: None,
            device_id: Some(0),
            serial_number: "SN-980".to_string(),
            model: "Samsung SSD 980 PRO".to_string(),
            firmware: "5B2Q".to_string(),
            kind: "NVMe M.2".to_string(),
            health_percent: Some(99),
            health_label: "Отличное".to_string(),
            available_spare: Some(100),
            power_on_hours: Some(500),
            power_cycles: Some(50),
            temp_c: Some(42),
            temperature_channels: Vec::new(),
            tbw_tb: Some(5.0),
            read_tb: Some(6.0),
        }];
        let merged = merge_lhm_storage_items(&mock_lhm, &mock_smart, Some(64.5));
        assert_eq!(merged.len(), 1);
        assert_eq!(merged[0].temp_c, Some(42.0));
        assert_eq!(merged[0].used_percent, Some(64.5));
        let mut wrong_drive = mock_lhm[0].clone();
        wrong_drive.device_id = Some(5);
        assert_eq!(
            merge_lhm_storage_items(&[wrong_drive], &mock_smart, None)[0].temp_c,
            None
        );
        let mut actual = mock_lhm[0].clone();
        actual.temperature_kind = Some("nvme_composite".into());
        actual.temp_c = Some(45.0);
        actual.temperature_channels.push(StorageTemperatureChannel {
            index: 11,
            name: "Critical Temperature".into(),
            kind: "critical_limit".into(),
            temp_c: 88.0,
        });
        assert_eq!(
            merge_lhm_storage_items(&[actual], &mock_smart, None)[0].temp_c,
            Some(45.0)
        );

        let items = build_storage_temp_items(&[]);
        println!("Storage temp items: {:#?}", items);
        assert!(
            !items.is_empty(),
            "Expected at least one volume or storage item"
        );
    }

    #[test]
    fn process_tree_counts_separate_direct_and_total_and_reject_reused_pids() {
        let procs = vec![
            // Оболочка Windows explorer.exe
            (6704, Some(4000), 100, "explorer.exe".to_string()),
            // Дочерний системный подпроцесс explorer.exe
            (1000, Some(6704), 150, "explorer.exe".to_string()),
            // Независимые приложения, запущенные пользователем через оболочку explorer.exe
            (25936, Some(6704), 200, "chrome.exe".to_string()),
            (25937, Some(25936), 210, "chrome.exe".to_string()),
            (25938, Some(25936), 211, "chrome.exe".to_string()),
            (22044, Some(6704), 220, "Antigravity.exe".to_string()),
            (22045, Some(22044), 221, "Antigravity.exe".to_string()),
            // Обычное дерево (не оболочка)
            (1001, Some(500), 100, "steam.exe".to_string()),
            (2001, Some(1001), 220, "steamwebhelper.exe".to_string()),
            (2002, Some(2001), 230, "steamwebhelper.exe".to_string()),
            // Повторное использование PID: процесс 3001 имеет parent_pid=1001,
            // но 3001 стартовал (50) раньше 1001 (100) — не должен крепиться!
            (3001, Some(1001), 50, "old.exe".to_string()),
        ];

        // The system branch includes apps directly launched by Explorer.
        let (exp_parent, exp_direct, exp_total) = compute_process_tree_counts(&procs, 6704);
        assert_eq!(exp_parent, None);
        assert_eq!(exp_direct, 3);
        assert_eq!(exp_total, 6);

        // chrome.exe сохраняет свой настоящий parent_pid (6704) и своё поддерево (2)
        let (chr_parent, chr_direct, chr_total) = compute_process_tree_counts(&procs, 25936);
        assert_eq!(chr_parent, Some(6704));
        assert_eq!(chr_direct, 2);
        assert_eq!(chr_total, 2);

        // steam.exe сохраняет полное поддерево 1 прямой + 1 внук = 2
        let (_, stm_direct, stm_total) = compute_process_tree_counts(&procs, 1001);
        assert_eq!(stm_direct, 1);
        assert_eq!(stm_total, 2);

        let (reused_parent, _, _) = compute_process_tree_counts(&procs, 3001);
        assert_eq!(
            reused_parent, None,
            "Process older than its apparent PPID must not link to reused PID"
        );
    }

    struct TempTestDir(std::path::PathBuf);

    impl TempTestDir {
        fn new(prefix: &str) -> Self {
            let unique = format!(
                "nexus_stage1_test_{}_{}_{}",
                prefix,
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_nanos()
            );
            let path = std::env::temp_dir().join(unique);
            std::fs::create_dir_all(&path).expect("failed to create temp test root");
            Self(path)
        }
    }

    impl Drop for TempTestDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[cfg(target_os = "windows")]
    struct ChildCleanupGuard(Option<std::process::Child>);

    #[cfg(target_os = "windows")]
    impl Drop for ChildCleanupGuard {
        fn drop(&mut self) {
            if let Some(mut child) = self.0.take() {
                let _ = child.kill();
                let _ = child.wait();
            }
        }
    }

    #[test]
    fn critical_process_guard_blocks_system_and_self_processes() {
        for pid in [0u32, 4u32, std::process::id()] {
            assert!(
                check_process_not_protected(pid, "custom.exe", None, None).is_err(),
                "PID {pid} must be blocked by backend guard"
            );
        }
        assert!(
            check_process_not_protected(99991, "custom.exe", None, Some(99991)).is_err(),
            "Active telemetry sidecar PID must be blocked"
        );

        let protected = [
            "System",
            "System Idle Process",
            "csrss.exe",
            "wininit.exe",
            "services.exe",
            "lsass.exe",
            "winlogon.exe",
            "smss.exe",
            "Registry",
            "dwm.exe",
            "svchost.exe",
            "explorer.exe",
            "nexus.exe",
            "nexus-hwmon.exe",
        ];
        for name in protected {
            assert!(
                check_process_not_protected(44444, name, None, None).is_err(),
                "Protected process name '{name}' must be rejected"
            );
            let fake_path = format!(r"C:\Windows\System32\{name}");
            assert!(
                check_process_not_protected(44444, "renamed_client.exe", Some(&fake_path), None)
                    .is_err(),
                "Protected exe path '{fake_path}' must be rejected even with spoofed name"
            );
        }

        assert!(
            check_process_not_protected(
                44445,
                "notepad.exe",
                Some(r"C:\Windows\System32\notepad.exe"),
                Some(99991),
            )
            .is_ok(),
            "Ordinary non-critical process must be allowed"
        );
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn pid_reuse_verification_rejects_mismatched_start_time_and_name() {
        use std::os::windows::process::CommandExt;
        use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System};

        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let child = crate::windows_host::system_command("ping.exe")
            .args(["-n", "30", "127.0.0.1"])
            .creation_flags(CREATE_NO_WINDOW)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .expect("ping.exe test child should spawn cleanly");
        let pid = child.id();
        let mut guard = ChildCleanupGuard(Some(child));

        let mut sys = System::new();
        let mut observed_start_time = 0u64;
        let mut observed_exe_path = String::new();
        for _ in 0..20 {
            sys.refresh_processes_specifics(
                ProcessesToUpdate::Some(&[Pid::from_u32(pid)]),
                true,
                ProcessRefreshKind::everything(),
            );
            if let Some(p) = sys.process(Pid::from_u32(pid)) {
                observed_start_time = p.start_time();
                observed_exe_path = p
                    .exe()
                    .map(|e| e.to_string_lossy().to_string())
                    .unwrap_or_default();
                if observed_start_time > 0 {
                    break;
                }
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        assert!(
            observed_start_time > 0,
            "Child start_time must be readable via sysinfo"
        );

        use std::os::windows::io::AsRawHandle;
        let creation = win_process_ffi::filetime_ticks(
            win_process_ffi::query_handle_creation(guard.0.as_ref().unwrap().as_raw_handle())
                .unwrap(),
        );

        // Mismatched start_time -> rejected (simulates PID reuse)
        let wrong_ticks = ProcessTargetIdentity {
            pid,
            start_time: observed_start_time,
            creation_filetime: Some((creation + 1).to_string()),
            name: "ping.exe".into(),
            exe_path: Some(observed_exe_path.clone()),
        };
        assert!(
            open_and_verify_process_target(&wrong_ticks, win_process_ffi::PROCESS_TERMINATE, None)
                .is_err()
        );
        let wrong_time = ProcessTargetIdentity {
            pid,
            start_time: observed_start_time + 5,
            creation_filetime: Some(creation.to_string()),
            name: "ping.exe".to_string(),
            exe_path: Some(observed_exe_path.clone()),
        };
        assert!(
            open_and_verify_process_target(&wrong_time, win_process_ffi::PROCESS_TERMINATE, None)
                .is_err(),
            "Mismatched start_time must fail anti-PID-reuse verification"
        );

        // Zero start_time -> rejected
        let zero_time = ProcessTargetIdentity {
            pid,
            start_time: 0,
            creation_filetime: Some(creation.to_string()),
            name: "ping.exe".to_string(),
            exe_path: None,
        };
        assert!(
            open_and_verify_process_target(&zero_time, win_process_ffi::PROCESS_TERMINATE, None)
                .is_err(),
            "Zero start_time must fail anti-PID-reuse verification"
        );

        // Wrong process name -> rejected
        let wrong_name = ProcessTargetIdentity {
            pid,
            start_time: observed_start_time,
            creation_filetime: Some(creation.to_string()),
            name: "completely_different.exe".to_string(),
            exe_path: Some(observed_exe_path.clone()),
        };
        assert!(
            open_and_verify_process_target(&wrong_name, win_process_ffi::PROCESS_TERMINATE, None)
                .is_err(),
            "Mismatched process name must fail verification"
        );

        // Wrong exe_path -> rejected
        let wrong_exe = ProcessTargetIdentity {
            pid,
            start_time: observed_start_time,
            creation_filetime: Some(creation.to_string()),
            name: "ping.exe".to_string(),
            exe_path: Some(r"C:\Temp\evil_fake_ping.exe".to_string()),
        };
        assert!(
            open_and_verify_process_target(&wrong_exe, win_process_ffi::PROCESS_TERMINATE, None)
                .is_err(),
            "Mismatched exe_path must fail verification"
        );

        // Exact identity -> verified HANDLE opens and terminates cleanly without taskkill
        let exact = ProcessTargetIdentity {
            pid,
            start_time: observed_start_time,
            creation_filetime: Some(creation.to_string()),
            name: "ping.exe".to_string(),
            exe_path: if observed_exe_path.is_empty() {
                None
            } else {
                Some(observed_exe_path)
            },
        };
        let handle =
            open_and_verify_process_target(&exact, win_process_ffi::PROCESS_TERMINATE, None)
                .expect("Exact ProcessTargetIdentity must open a verified handle");
        let term_ok = unsafe { win_process_ffi::TerminateProcess(handle.0, 1) };
        drop(handle);
        assert_ne!(
            term_ok, 0,
            "TerminateProcess via verified handle should succeed"
        );
        if let Some(ref mut ch) = guard.0 {
            let _ = ch.wait();
        }
        guard.0 = None;
    }

    #[test]
    fn tree_kill_validator_rejects_shell_promoted_unrelated_reused_and_protected_targets() {
        let snapshot = vec![
            LiveProcSnap {
                pid: 6704,
                ppid: Some(4000),
                start_time: 100,
                creation_ticks: None,
                name: "explorer.exe".to_string(),
                exe_path: r"C:\Windows\explorer.exe".to_string(),
            },
            LiveProcSnap {
                pid: 25936,
                ppid: Some(6704),
                start_time: 200,
                creation_ticks: None,
                name: "chrome.exe".to_string(),
                exe_path: r"C:\Program Files\Google\Chrome\Application\chrome.exe".to_string(),
            },
            LiveProcSnap {
                pid: 25937,
                ppid: Some(25936),
                start_time: 210,
                creation_ticks: None,
                name: "chrome.exe".to_string(),
                exe_path: r"C:\Program Files\Google\Chrome\Application\chrome.exe".to_string(),
            },
            LiveProcSnap {
                pid: 1001,
                ppid: Some(6704),
                start_time: 300,
                creation_ticks: None,
                name: "steam.exe".to_string(),
                exe_path: r"C:\Program Files (x86)\Steam\steam.exe".to_string(),
            },
            LiveProcSnap {
                pid: 1002,
                ppid: Some(1001),
                start_time: 310,
                creation_ticks: None,
                name: "steamwebhelper.exe".to_string(),
                exe_path: r"C:\Program Files (x86)\Steam\bin\cef\steamwebhelper.exe".to_string(),
            },
            LiveProcSnap {
                pid: 9001,
                ppid: Some(1001),
                start_time: 400,
                creation_ticks: None,
                name: "svchost.exe".to_string(),
                exe_path: r"C:\Windows\System32\svchost.exe".to_string(),
            },
        ];

        let explorer_root = ProcessTargetIdentity {
            pid: 6704,
            start_time: 100,
            creation_filetime: None,
            name: "explorer.exe".to_string(),
            exe_path: None,
        };
        assert!(
            validate_tree_kill_batch(
                &explorer_root,
                std::slice::from_ref(&explorer_root),
                &snapshot,
                55555,
                None,
            )
            .is_err(),
            "Killing explorer.exe tree must always be rejected"
        );

        let chrome_root = ProcessTargetIdentity {
            pid: 25936,
            start_time: 200,
            creation_filetime: None,
            name: "chrome.exe".to_string(),
            exe_path: Some(r"C:\Program Files\Google\Chrome\Application\chrome.exe".to_string()),
        };
        let chrome_child = ProcessTargetIdentity {
            pid: 25937,
            start_time: 210,
            creation_filetime: None,
            name: "chrome.exe".to_string(),
            exe_path: Some(r"C:\Program Files\Google\Chrome\Application\chrome.exe".to_string()),
        };
        let valid_chrome = validate_tree_kill_batch(
            &chrome_root,
            &[chrome_child.clone(), chrome_root.clone()],
            &snapshot,
            55555,
            None,
        )
        .expect("Clean app subtree targets in displayed NEXUS tree must be accepted");
        assert_eq!(valid_chrome.len(), 2);

        // Smuggling an unrelated process (steam.exe) into chrome_root's kill batch -> rejected
        let unrelated_steam = ProcessTargetIdentity {
            pid: 1001,
            start_time: 300,
            creation_filetime: None,
            name: "steam.exe".to_string(),
            exe_path: None,
        };
        assert!(
            validate_tree_kill_batch(
                &chrome_root,
                &[chrome_child.clone(), unrelated_steam, chrome_root.clone()],
                &snapshot,
                55555,
                None,
            )
            .is_err(),
            "Targets outside verified subtree must be rejected"
        );

        // PID reuse on child -> rejected
        let reused_child = ProcessTargetIdentity {
            pid: 25937,
            start_time: 999,
            creation_filetime: None,
            name: "chrome.exe".to_string(),
            exe_path: None,
        };
        assert!(
            validate_tree_kill_batch(
                &chrome_root,
                &[reused_child, chrome_root.clone()],
                &snapshot,
                55555,
                None,
            )
            .is_err(),
            "Child with mismatched start_time must be rejected"
        );

        // Subtree containing protected descendant (svchost.exe under steam.exe) -> rejected
        let steam_root = ProcessTargetIdentity {
            pid: 1001,
            start_time: 300,
            creation_filetime: None,
            name: "steam.exe".to_string(),
            exe_path: None,
        };
        let steam_child = ProcessTargetIdentity {
            pid: 1002,
            start_time: 310,
            creation_filetime: None,
            name: "steamwebhelper.exe".to_string(),
            exe_path: None,
        };
        assert!(
            validate_tree_kill_batch(
                &steam_root,
                &[steam_child, steam_root.clone()],
                &snapshot,
                55555,
                None,
            )
            .is_err(),
            "Subtree containing any protected descendant must abort whole tree kill"
        );
    }

    #[test]
    fn startup_folder_validation_allows_toggle_and_remove_in_allowed_dir() {
        let root = TempTestDir::new("startup_allowed");
        let startup_dir = root.0.join("Startup");
        std::fs::create_dir_all(&startup_dir).unwrap();
        let lnk = startup_dir.join("MyApp.lnk");
        let disabled_lnk = startup_dir.join("MyApp.lnk.disabled");
        std::fs::write(&lnk, b"dummy shortcut").unwrap();

        let base_str = lnk.to_string_lossy().to_string();
        let allowed = vec![startup_dir.clone()];

        let toggled_name = toggle_startup_folder_entry_in_dirs(&base_str, false, &allowed)
            .expect("Disable in allowed Startup dir must succeed");
        assert_eq!(toggled_name, ("MyApp.lnk".into(), true));
        assert!(!lnk.exists());
        assert!(disabled_lnk.exists());

        toggle_startup_folder_entry_in_dirs(&base_str, true, &allowed)
            .expect("Enable from .disabled in allowed Startup dir must succeed");
        assert!(lnk.exists());
        assert!(!disabled_lnk.exists());

        // Also test removing when disabled
        toggle_startup_folder_entry_in_dirs(&base_str, false, &allowed).unwrap();
        remove_startup_folder_entry_in_dirs(&base_str, &allowed)
            .expect("Remove in allowed Startup dir must succeed");
        assert!(!lnk.exists());
        assert!(!disabled_lnk.exists());
    }

    #[test]
    fn startup_folder_validation_rejects_outside_and_fake_dirs() {
        let root = TempTestDir::new("startup_outside");
        let startup_dir = root.0.join("Startup");
        let fake_dir = root.0.join("Startup_fake");
        let sub_dir = startup_dir.join("Nested");
        std::fs::create_dir_all(&startup_dir).unwrap();
        std::fs::create_dir_all(&fake_dir).unwrap();
        std::fs::create_dir_all(&sub_dir).unwrap();

        let outside_file = root.0.join("secret.txt");
        let fake_file = fake_dir.join("evil.lnk");
        let nested_file = sub_dir.join("nested.lnk");
        std::fs::write(&outside_file, b"keep").unwrap();
        std::fs::write(&fake_file, b"keep").unwrap();
        std::fs::write(&nested_file, b"keep").unwrap();

        let allowed = vec![startup_dir.clone()];
        for raw in [&outside_file, &fake_file, &nested_file, &sub_dir] {
            let s = raw.to_string_lossy().to_string();
            assert!(
                toggle_startup_folder_entry_in_dirs(&s, false, &allowed).is_err(),
                "Toggle outside allowed Startup dir must be rejected: {s}"
            );
            assert!(
                remove_startup_folder_entry_in_dirs(&s, &allowed).is_err(),
                "Remove outside allowed Startup dir must be rejected: {s}"
            );
        }
        assert!(outside_file.exists());
        assert!(fake_file.exists());
        assert!(nested_file.exists());
        assert!(sub_dir.exists());
    }

    #[test]
    fn startup_folder_validation_rejects_dot_dot_traversal() {
        let root = TempTestDir::new("startup_traversal");
        let startup_dir = root.0.join("Startup");
        std::fs::create_dir_all(&startup_dir).unwrap();
        let outside_secret = root.0.join("secret.txt");
        std::fs::write(&outside_secret, b"must remain untouched").unwrap();

        let traversal = format!("{}\\..\\secret.txt", startup_dir.to_string_lossy());
        let allowed = vec![startup_dir];
        assert!(toggle_startup_folder_entry_in_dirs(&traversal, false, &allowed).is_err());
        assert!(remove_startup_folder_entry_in_dirs(&traversal, &allowed).is_err());
        assert!(outside_secret.exists());
    }

    #[test]
    fn startup_folder_validation_handles_disabled_and_blocks_invalid_names() {
        let root = TempTestDir::new("startup_names");
        let startup_dir = root.0.join("Startup");
        std::fs::create_dir_all(&startup_dir).unwrap();

        let desktop_ini = startup_dir.join("desktop.ini");
        let double_disabled = startup_dir.join("App.lnk.disabled.disabled");
        let already_disabled_arg = startup_dir.join("App.lnk.disabled");
        let nonexistent = startup_dir.join("DoesNotExist.lnk");
        std::fs::write(&desktop_ini, b"[.ShellClassInfo]").unwrap();
        std::fs::write(&double_disabled, b"bad").unwrap();
        std::fs::write(&already_disabled_arg, b"disabled").unwrap();

        let allowed = vec![startup_dir];
        for bad in [
            &desktop_ini,
            &double_disabled,
            &already_disabled_arg,
            &nonexistent,
        ] {
            let s = bad.to_string_lossy().to_string();
            assert!(
                toggle_startup_folder_entry_in_dirs(&s, false, &allowed).is_err(),
                "Must reject invalid filename or missing target: {s}"
            );
            assert!(
                remove_startup_folder_entry_in_dirs(&s, &allowed).is_err(),
                "Must reject remove for invalid filename or missing target: {s}"
            );
        }
        assert!(desktop_ini.exists());
        assert!(double_disabled.exists());
        assert!(already_disabled_arg.exists());
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn startup_folder_validation_rejects_reparse_points_and_symlinks() {
        use std::os::windows::process::CommandExt;

        let root = TempTestDir::new("startup_reparse");
        let startup_dir = root.0.join("Startup");
        let external_dir = root.0.join("External");
        std::fs::create_dir_all(&startup_dir).unwrap();
        std::fs::create_dir_all(&external_dir).unwrap();

        let external_file = external_dir.join("victim.txt");
        std::fs::write(&external_file, b"important").unwrap();

        // NTFS directory junction inside Startup works without elevation and triggers FILE_ATTRIBUTE_REPARSE_POINT
        let junction_path = startup_dir.join("LinkDir.lnk");
        let junction_disabled = startup_dir.join("LinkDir.lnk.disabled");
        let mklink_status = crate::windows_host::system_command("cmd")
            .args([
                "/C",
                "mklink",
                "/J",
                &junction_path.to_string_lossy(),
                &external_dir.to_string_lossy(),
            ])
            .creation_flags(0x0800_0000)
            .status()
            .expect("cmd mklink /J should execute");
        assert!(
            mklink_status.success(),
            "NTFS junction creation must succeed"
        );

        let allowed = vec![startup_dir.clone()];
        let j_str = junction_path.to_string_lossy().to_string();
        assert!(
            toggle_startup_folder_entry_in_dirs(&j_str, false, &allowed).is_err(),
            "Reparse point/junction in Startup dir must be rejected by toggle"
        );
        assert!(
            remove_startup_folder_entry_in_dirs(&j_str, &allowed).is_err(),
            "Reparse point/junction in Startup dir must be rejected by remove"
        );
        assert!(junction_path.exists());
        assert!(!junction_disabled.exists());
        assert!(external_file.exists());

        // File symlink test if Developer Mode / SeCreateSymbolicLinkPrivilege allows it
        let symlink_path = startup_dir.join("SymApp.lnk");
        if std::os::windows::fs::symlink_file(&external_file, &symlink_path).is_ok() {
            let s_str = symlink_path.to_string_lossy().to_string();
            assert!(
                toggle_startup_folder_entry_in_dirs(&s_str, false, &allowed).is_err(),
                "File symlink in Startup dir must be rejected by toggle"
            );
            assert!(
                remove_startup_folder_entry_in_dirs(&s_str, &allowed).is_err(),
                "File symlink in Startup dir must be rejected by remove"
            );
            assert!(symlink_path.exists());
            assert!(external_file.exists());
        }

        // Remove junction itself cleanly before TempTestDir drops
        let _ = std::fs::remove_dir(&junction_path);
    }

    #[test]
    fn storage_scanner_isolated_tokens_prevent_new_scan_from_resuming_cancelled_scan() {
        let coordinator = Arc::new(StorageScanCoordinator::new());

        // Запускаем Сканирование #1 и отменяем его по его собственному scan_id
        let guard1 = coordinator.begin_scan(r"C:\".to_string());
        assert_eq!(
            coordinator.active_scan_snapshot(),
            Some((guard1.scan_id, r"C:\".to_string()))
        );
        assert!(coordinator.cancel_scan(Some(guard1.scan_id)));
        assert!(guard1.cancel_token.load(Ordering::SeqCst));

        // Запускаем Сканирование #2, пока guard1 еще не освободился:
        // токен guard1 должен остаться отменённым (true), а токен guard2 должен быть активным (false)
        let guard2 = coordinator.begin_scan(r"D:\".to_string());
        assert_ne!(guard1.scan_id, guard2.scan_id);
        assert!(
            guard1.cancel_token.load(Ordering::SeqCst),
            "Starting a new scan must NEVER reset cancellation token of old scan #1"
        );
        assert!(
            !guard2.cancel_token.load(Ordering::SeqCst),
            "New scan #2 must start with its own fresh non-cancelled token"
        );
        assert_eq!(
            coordinator.active_scan_snapshot(),
            Some((guard2.scan_id, r"D:\".to_string()))
        );

        // Освобождение guard1 по Drop НЕ должно сбрасывать активное сканирование #2
        drop(guard1);
        assert_eq!(
            coordinator.active_scan_snapshot(),
            Some((guard2.scan_id, r"D:\".to_string()))
        );

        // Отмена несуществующего scan_id не должна трогать активный guard2
        assert!(!coordinator.cancel_scan(Some(999_999)));
        assert!(!guard2.cancel_token.load(Ordering::SeqCst));

        // Завершение / Drop guard2 полностью освобождает состояние координатора
        drop(guard2);
        assert_eq!(coordinator.active_scan_snapshot(), None);
    }

    #[test]
    fn startup_reports_unconfirmed_and_partial_mutations_without_claiming_success() {
        let item: StartupItem = serde_json::from_value(serde_json::json!({
            "id": "fixture", "name": "demo", "command": "local", "clean_path": "",
            "location": "fixture", "enabled": false, "file_exists": true, "phantom": false
        }))
        .unwrap();
        let mut snapshot = StartupSnapshot {
            items: HashMap::from([(item.id.clone(), item.clone())]),
            observed_at: Some(12),
        };
        let mut item = item;
        item.id = r"dir|C:/Fixture/demo.exe".into();
        item.command = "C:/Fixture/demo.exe.disabled".into();
        item.clean_path = item.command.clone();
        let mut active_path = item.clone();
        active_path.command = "C:/Fixture/demo.exe".into();
        active_path.clean_path = active_path.command.clone();
        let unconfirmed =
            toggle_and_verify_startup(&mut snapshot, &item, true, |_, _| Ok(()), Vec::new);
        assert_eq!(unconfirmed.status, StartupToggleStatus::Unconfirmed);
        assert!(unconfirmed.item.is_none());
        let partial = toggle_and_verify_startup(
            &mut snapshot,
            &item,
            true,
            |_, _| {
                Err(StartupWriteFailure {
                    detail: "approval denied".into(),
                    prior_change: true,
                })
            },
            || vec![active_path.clone()],
        );
        assert_eq!(partial.status, StartupToggleStatus::Partial);
        let current = partial.item.unwrap();
        assert!(!current.enabled);
        assert_eq!(snapshot.items[&item.id].command, active_path.command);
        active_path.enabled = true;
        let retried = toggle_and_verify_startup(
            &mut snapshot,
            &current,
            true,
            |_, _| Ok(()),
            || vec![active_path],
        );
        assert_eq!(retried.status, StartupToggleStatus::Applied);
        assert!(retried.item.unwrap().enabled);
        assert_eq!(snapshot.observed_at, None);
    }

    #[test]
    fn storage_index_budget_and_generation_are_bounded_independently() {
        use std::ffi::OsStr;
        let budget = IndexBudget {
            objects: AtomicU64::new(2),
            estimated_bytes: AtomicU64::new(1024),
        };
        assert!(budget.reserve(OsStr::new("中文")));
        assert!(budget.reserve(OsStr::new("кириллица")));
        assert!(!budget.reserve(OsStr::new("c")));
        let bytes = IndexBudget {
            objects: AtomicU64::new(20),
            estimated_bytes: AtomicU64::new(193),
        };
        assert!(!bytes.reserve(OsStr::new("large")));
        let coordinator = Arc::new(StorageScanCoordinator::new());
        let first = coordinator.begin_scan("C:/Fixture".into());
        let index = storage_index::StorageIndex {
            path: PathBuf::from("C:/Fixture"),
            root: Default::default(),
            is_partial: false,
            coverage: Default::default(),
            largest: Default::default(),
            page_revision: Default::default(),
            empty_checks: Default::default(),
        };
        coordinator.store_index(first.scan_id, index).unwrap();
        assert!(coordinator.index_is_current(first.scan_id));
        let next = coordinator.begin_scan(r"c:\fixture".into());
        assert!(!coordinator.index_is_current(first.scan_id));
        assert!(first.cancel_token.load(Ordering::SeqCst));
        assert!(!next.cancel_token.load(Ordering::SeqCst));
    }

    #[cfg(windows)]
    #[test]
    fn storage_subdirectory_requires_the_pinned_indices_parent() {
        let root = tempfile::tempdir().unwrap();
        let a = root.path().join("А");
        let b = root.path().join("Б");
        let child = a.join("Папка");
        std::fs::create_dir_all(&child).unwrap();
        std::fs::create_dir(&b).unwrap();
        let anchors_a = cleanup_fs::pin_directories(&a, true).unwrap();
        let anchors_b = cleanup_fs::pin_directories(&b, true).unwrap();
        assert!(cleanup_fs::open_storage_subdirectory(&child, anchors_a.last().unwrap()).is_ok());
        assert!(cleanup_fs::open_storage_subdirectory(&child, anchors_b.last().unwrap()).is_err());
    }

    #[cfg(windows)]
    #[test]
    fn storage_scans_unicode_hardlinks_as_distinct_logical_entries() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("данные");
        std::fs::create_dir(&data).unwrap();
        let original = data.join("原本.txt");
        let link = dir.path().join("ссылка.txt");
        std::fs::write(&original, b"1234").unwrap();
        std::fs::hard_link(&original, &link).unwrap();
        let coordinator = Arc::new(StorageScanCoordinator::new());
        let scan = tauri::async_runtime::block_on(execute_drive_storage_scan_test(
            coordinator,
            dir.path().to_string_lossy().into_owned(),
            false,
        ))
        .unwrap();
        assert_eq!(
            (
                scan.total_files_count,
                scan.total_scanned_bytes,
                scan.total_dirs_count
            ),
            (2, 8, 2)
        );
        assert!(!scan.is_partial);
    }

    #[test]
    fn storage_scanner_reports_partial_results_and_skipped_items() {
        let root = TempTestDir::new("storage_partial");
        let docs_dir = root.0.join("Docs");
        let denied_dir = root.0.join("LockedFolder");
        std::fs::create_dir_all(&docs_dir).unwrap();
        std::fs::create_dir_all(&denied_dir).unwrap();

        let f1 = docs_dir.join("movie.mp4");
        let f2 = docs_dir.join("notes.txt");
        std::fs::write(&f1, vec![b'a'; 2048]).unwrap();
        std::fs::write(&f2, vec![b'b'; 512]).unwrap();

        let coordinator = Arc::new(StorageScanCoordinator::new());

        // 1. Полное сканирование доступного каталога -> is_partial == false
        let clean = tauri::async_runtime::block_on(execute_drive_storage_scan_test(
            Arc::clone(&coordinator),
            docs_dir.to_string_lossy().to_string(),
            true,
        ))
        .expect("Clean directory scan must succeed");
        assert!(!clean.is_partial);
        assert_eq!(clean.total_files_count, 2);
        assert_eq!(clean.total_scanned_bytes, 2560);
        assert_eq!(clean.total_dirs_count, 1);
        assert_eq!(clean.excluded_count, 0);
        assert!(clean.diagnostics.unwrap().json_bytes > 0);
        assert!(clean.scan_id >= 1);
        assert_eq!(clean.skipped_dirs_count, 0);
        assert_eq!(coordinator.active_scan_snapshot(), None);

        // 2. Прямая проверка фиксации недоступного/исчезнувшего каталога в scan_worker_loop
        let shared = ScanShared {
            budget: IndexBudget::default(),
            folders: AtomicU64::new(0),
            excluded: AtomicU64::new(0),
            profiling: false,
            timings_ns: std::array::from_fn(|_| AtomicU64::new(0)),
            files: AtomicU64::new(0),
            bytes: AtomicU64::new(0),
            cats: std::array::from_fn(|_| AtomicU64::new(0)),
            top: Mutex::new(BinaryHeap::new()),
            top_floor: AtomicU64::new(0),
            skipped_dirs: AtomicU64::new(0),
            access_denied_dirs: AtomicU64::new(0),
            skipped_files: AtomicU64::new(0),
            skipped_samples: Mutex::new(Vec::new()),
            issues: std::array::from_fn(|_| AtomicU64::new(0)),
            issue_samples: std::array::from_fn(|_| Mutex::new(Vec::new())),
        };
        let token = AtomicBool::new(false);
        let missing_dir = root.0.join("DoesNotExistAnymore");
        let _ = scan_worker_loop(&missing_dir, 1, None, &shared, &token);
        assert_eq!(shared.skipped_dirs.load(Ordering::Relaxed), 1);
        assert!(!shared.skipped_samples.lock().unwrap().is_empty());

        // 3. Проверка Access Denied на Windows поддиректории через icacls + RAII-восстановление прав
        #[cfg(target_os = "windows")]
        {
            struct AclResetGuard {
                path: PathBuf,
                user: String,
            }
            impl Drop for AclResetGuard {
                fn drop(&mut self) {
                    use std::os::windows::process::CommandExt;
                    let _ = std::process::Command::new("icacls")
                        .args([
                            &self.path.to_string_lossy().to_string(),
                            "/remove:d",
                            &self.user,
                        ])
                        .creation_flags(0x0800_0000)
                        .output();
                }
            }

            if let Ok(user) = std::env::var("USERNAME") {
                use std::os::windows::process::CommandExt;
                let denied_str = denied_dir.to_string_lossy().to_string();
                let deny_rule = format!("{user}:(OI)(CI)R");
                let status = std::process::Command::new("icacls")
                    .args([&denied_str, "/deny", &deny_rule])
                    .creation_flags(0x0800_0000)
                    .output();
                let _acl_guard = AclResetGuard {
                    path: denied_dir.clone(),
                    user,
                };
                if let Ok(out) = status {
                    if out.status.success() && std::fs::read_dir(&denied_dir).is_err() {
                        let partial = tauri::async_runtime::block_on(
                            execute_drive_storage_scan_test(
                                Arc::clone(&coordinator),
                                root.0.to_string_lossy().to_string(),
                                false,
                            ),
                        )
                        .expect(
                            "Parent scan with unreadable subdir should still return partial result",
                        );
                        assert!(
                            partial.is_partial,
                            "Scan must report is_partial when subdir denied"
                        );
                        assert!(partial.skipped_dirs_count >= 1);
                        assert!(partial.access_denied_count >= 1);
                        assert!(!partial.skipped_samples.is_empty());
                    }
                }
            }
        }
    }

    #[test]
    fn hwmon_watchdog_detects_missing_child_and_stale_heartbeat_while_respecting_driver_blocked() {
        let base = Instant::now();

        // 1. Первоначальный сбой запуска (child == None, initial_spawn_attempted == true) -> автоматический рестарт
        let mut wd = HwmonWatchdogState {
            status: HwmonStatus::Offline,
            initial_spawn_attempted: true,
            last_error: Some("spawn failed".to_string()),
            last_spawn_at: Some(base),
            ..HwmonWatchdogState::default()
        };
        assert_eq!(
            evaluate_hwmon_watchdog_step(&mut wd, false, None, base + Duration::from_secs(2)),
            HwmonWatchdogAction::RestartAfterBackoff {
                delay_secs: 1,
                kill_hung_child: false,
            }
        );
        assert_eq!(wd.status, HwmonStatus::Restarting);
        assert_eq!(wd.restart_count, 1);

        // 2. Живой сайдкар со свежей телеметрией -> Idle и stale == false
        wd.restart_count = 0;
        wd.status = HwmonStatus::Ready;
        wd.last_sample_at = Some(base + Duration::from_secs(10));
        let (stale_fresh, age_fresh) =
            compute_hwmon_staleness(&wd, true, base + Duration::from_secs(12));
        assert!(!stale_fresh);
        assert_eq!(age_fresh, Some(2_000));
        assert_eq!(
            evaluate_hwmon_watchdog_step(&mut wd, true, None, base + Duration::from_secs(12)),
            HwmonWatchdogAction::Idle
        );

        // 3. Данные старше 5с -> определяются как устаревшие (telemetry_stale == true), пока ещё до таймаута heartbeat
        let (stale_warn, age_warn) =
            compute_hwmon_staleness(&wd, true, base + Duration::from_secs(16));
        assert!(stale_warn);
        assert_eq!(age_warn, Some(6_000));
        assert_eq!(
            evaluate_hwmon_watchdog_step(&mut wd, true, None, base + Duration::from_secs(16)),
            HwmonWatchdogAction::Idle
        );

        // 4. Отсутствие свежей телеметрии > 10с при живом процессе -> watchdog убивает подвисший Child и перезапускает
        assert_eq!(
            evaluate_hwmon_watchdog_step(&mut wd, true, None, base + Duration::from_secs(21)),
            HwmonWatchdogAction::RestartAfterBackoff {
                delay_secs: 1,
                kill_hung_child: true,
            }
        );

        // 5. Подвисший стартовый запуск (child жив >= 12с, но ни одного снимка не пришло) -> kill_hung_child + рестарт
        let mut wd_boot_hang = HwmonWatchdogState {
            initial_spawn_attempted: true,
            last_spawn_at: Some(base),
            last_sample_at: None,
            ..HwmonWatchdogState::default()
        };
        assert_eq!(
            evaluate_hwmon_watchdog_step(&mut wd_boot_hang, false, None, base),
            HwmonWatchdogAction::Idle
        );
        assert_eq!(
            evaluate_hwmon_watchdog_step(
                &mut wd_boot_hang,
                true,
                None,
                base + Duration::from_secs(13)
            ),
            HwmonWatchdogAction::RestartAfterBackoff {
                delay_secs: 1,
                kill_hung_child: true,
            }
        );

        // 6. Заблокированный драйвер (HVCI / WinRing0) -> DriverBlocked без бесконечных перезапусков
        let mut wd_blocked = HwmonWatchdogState {
            initial_spawn_attempted: true,
            ..HwmonWatchdogState::default()
        };
        assert_eq!(
            evaluate_hwmon_watchdog_step(
                &mut wd_blocked,
                false,
                Some(Some(1275)),
                base + Duration::from_secs(1)
            ),
            HwmonWatchdogAction::StopWithFailure {
                kill_hung_child: false,
                driver_blocked: true,
            }
        );
        assert_eq!(wd_blocked.status, HwmonStatus::DriverBlocked);
        assert_eq!(
            evaluate_hwmon_watchdog_step(
                &mut wd_blocked,
                false,
                None,
                base + Duration::from_secs(5)
            ),
            HwmonWatchdogAction::Idle
        );

        // 7. Лимит автоматических перезапусков (не более 5)
        let mut wd_cap = HwmonWatchdogState {
            initial_spawn_attempted: true,
            ..HwmonWatchdogState::default()
        };
        let expected_delays = [1u64, 3, 5, 10, 10];
        for expected_delay in expected_delays {
            assert_eq!(
                evaluate_hwmon_watchdog_step(&mut wd_cap, false, None, base),
                HwmonWatchdogAction::RestartAfterBackoff {
                    delay_secs: expected_delay,
                    kill_hung_child: false,
                }
            );
        }
        assert_eq!(
            evaluate_hwmon_watchdog_step(&mut wd_cap, false, None, base),
            HwmonWatchdogAction::StopWithFailure {
                kill_hung_child: false,
                driver_blocked: false,
            }
        );
        assert_eq!(wd_cap.status, HwmonStatus::Offline);
        assert!(wd_cap.auto_restarts_exhausted);
        assert!(
            wd_cap
                .last_error
                .as_deref()
                .unwrap()
                .contains("Процесс службы датчиков не запущен")
        );
        assert_eq!(
            evaluate_hwmon_watchdog_step(&mut wd_cap, false, None, base),
            HwmonWatchdogAction::Idle
        );

        // 8. Корректное завершение watchdog при закрытии приложения
        wd_cap.shutdown_requested = true;
        assert_eq!(
            evaluate_hwmon_watchdog_step(&mut wd_cap, false, None, base),
            HwmonWatchdogAction::ExitThread
        );
    }

    #[test]
    fn hwmon_generation_rejects_old_cache_replay_and_closed_stream() {
        let base = Instant::now();
        let mut wd = HwmonWatchdogState {
            generation: 9,
            ..Default::default()
        };
        let mut packet = HardwareTelemetry {
            generation: 9,
            protocol_version: 1,
            sample_sequence: 1,
            timestamp_ms: 10_000,
            sidecar_online: true,
            partial: true,
            ..Default::default()
        };
        packet.gpus.push(GpuTelemetry {
            load_percent: Some(0.0),
            ..Default::default()
        });
        assert_eq!(
            parse_hwmon_sample(&serde_json::to_string(&packet).unwrap())
                .unwrap()
                .gpus[0]
                .load_percent,
            Some(0.0)
        );
        assert_eq!(packet.cpu.package_temp_c, None);
        assert!(valid_hwmon_observation(&wd, &packet, 10_050));
        wd.last_sequence = packet.sample_sequence;
        wd.last_timestamp_ms = packet.timestamp_ms;
        accept_hwmon_sample(&mut wd, base);
        let cache = Mutex::new(Some(packet.clone()));
        assert!(hwmon_current_generation(&wd, &cache).is_some());
        accept_hwmon_observed_sample(&mut wd, base + Duration::from_secs(4), 4_000);
        assert!(compute_hwmon_staleness(&wd, true, base + Duration::from_secs(5)).0);
        assert!(!valid_hwmon_observation(&wd, &packet, 10_050));
        assert_eq!(
            compute_hwmon_staleness(&wd, true, base + HWMON_STALE_THRESHOLD),
            (true, Some(5000))
        );
        wd.stream_closed = true;
        assert!(compute_hwmon_staleness(&wd, true, base).0);
        assert!(matches!(
            evaluate_hwmon_watchdog_step(&mut wd, true, None, base),
            HwmonWatchdogAction::RestartAfterBackoff { .. }
        ));
        advance_hwmon_generation(&mut wd);
        assert!(!accepts_hwmon_generation(&wd, 9));
        assert!(hwmon_current_generation(&wd, &cache).is_none());
        assert!(!valid_hwmon_observation(&wd, &packet, 15_000));
        packet.timestamp_ms = 15_000;
        assert!(valid_hwmon_observation(&wd, &packet, 15_000));
        accept_hwmon_sample(&mut wd, base);
        assert!(hwmon_current_generation(&wd, &cache).is_none());

        packet.protocol_version = 2;
        assert!(parse_hwmon_sample(&serde_json::to_string(&packet).unwrap()).is_none());
        packet.protocol_version = 1;
        packet.gpus = vec![GpuTelemetry::default(); 33];
        assert!(parse_hwmon_sample(&serde_json::to_string(&packet).unwrap()).is_none());
        assert_eq!(cpu_load_reading(0, 0.0), None);
        assert_eq!(cpu_load_reading(1, 0.0), Some(0.0));
        assert_eq!(cpu_load_reading(1, f32::NAN), None);
    }

    #[test]
    fn hwmon_accepts_partial_snapshots_but_requires_a_valid_handshake() {
        let mut packet = HardwareTelemetry {
            sidecar_online: true,
            timestamp_ms: 123,
            protocol_version: 1,
            sample_sequence: 1,
            cpu: CpuTelemetry {
                package_temp_unavailable: Some(CpuPackageUnavailable::PawnioNotInstalled),
                ..CpuTelemetry::default()
            },
            gpus: vec![GpuTelemetry {
                core_temp_c: Some(51.0),
                ..GpuTelemetry::default()
            }],
            ..HardwareTelemetry::default()
        };
        let json = serde_json::to_string(&packet).unwrap();
        let snapshot = parse_hwmon_sample(&json).unwrap();
        assert_eq!(snapshot.cpu.package_temp_c, None);
        assert!(matches!(
            snapshot.cpu.package_temp_unavailable,
            Some(CpuPackageUnavailable::PawnioNotInstalled)
        ));
        assert_eq!(snapshot.gpus[0].core_temp_c, Some(51.0));
        assert!(parse_hwmon_sample("{ invalid").is_none());
        assert!(parse_hwmon_sample("{\"timestamp_ms\":123}").is_none());
        packet.sidecar_online = false;
        assert!(parse_hwmon_sample(&serde_json::to_string(&packet).unwrap()).is_none());
        let base = Instant::now();
        let mut wd = HwmonWatchdogState {
            status: HwmonStatus::Restarting,
            last_spawn_at: Some(base),
            malformed_sample: true,
            ..HwmonWatchdogState::default()
        };
        assert_eq!(
            evaluate_hwmon_watchdog_step(&mut wd, true, None, base + Duration::from_secs(1)),
            HwmonWatchdogAction::Idle
        );
        assert!(matches!(
            evaluate_hwmon_watchdog_step(&mut wd, true, None, base + HWMON_STARTUP_GRACE),
            HwmonWatchdogAction::RestartAfterBackoff {
                kill_hung_child: true,
                ..
            }
        ));
        assert_eq!(wd.last_failure.unwrap().stage, "startup_protocol");
        assert!(accept_hwmon_sample(&mut wd, base + HWMON_STARTUP_GRACE));
        assert_eq!(wd.status, HwmonStatus::Ready);
        assert!(!wd.malformed_sample);
    }

    #[test]
    fn hwmon_stops_on_missing_runtime_and_manual_restart_clears_the_previous_generation() {
        let base = Instant::now();
        let mut wd = HwmonWatchdogState {
            generation: 4,
            initial_spawn_attempted: true,
            ..Default::default()
        };
        assert!(matches!(
            evaluate_hwmon_watchdog_step(&mut wd, false, Some(Some(0x80008096u32 as i32)), base),
            HwmonWatchdogAction::StopWithFailure {
                driver_blocked: false,
                ..
            }
        ));
        assert_eq!(wd.restart_count, 0);
        assert!(wd.last_error.as_deref().unwrap().contains("0x80008096"));
        let old_generation = wd.generation;
        let generation = begin_hwmon_manual_restart(&mut wd).unwrap();
        assert!(!accepts_hwmon_generation(&wd, old_generation));
        assert!(accepts_hwmon_generation(&wd, generation));
        assert!(begin_hwmon_manual_restart(&mut wd).is_none());
        assert_eq!(
            evaluate_hwmon_watchdog_step(&mut wd, false, Some(Some(1)), base),
            HwmonWatchdogAction::Idle
        );
        wd.manual_restart_in_progress = false;
        assert!(accept_hwmon_sample(&mut wd, base));
        assert_eq!(wd.status, HwmonStatus::Ready);
        assert!(wd.last_error.is_none());
    }

    #[test]
    fn hwmon_keeps_retry_budget_across_short_runs_and_recovers_after_stable_samples() {
        let base = Instant::now();
        let mut wd = HwmonWatchdogState {
            initial_spawn_attempted: true,
            ..Default::default()
        };
        for attempt in 1..=HWMON_MAX_AUTO_RESTARTS {
            let tick = base + Duration::from_secs(u64::from(attempt - 1) * 2);
            wd.ready_since = None;
            accept_hwmon_sample(&mut wd, tick);
            assert!(matches!(
                evaluate_hwmon_watchdog_step(&mut wd, false, Some(Some(1)), tick),
                HwmonWatchdogAction::RestartAfterBackoff { .. }
            ));
            assert_eq!(wd.restart_count, attempt);
        }
        wd.ready_since = None;
        accept_hwmon_sample(&mut wd, base + Duration::from_secs(10));
        assert!(matches!(
            evaluate_hwmon_watchdog_step(
                &mut wd,
                false,
                Some(Some(1)),
                base + Duration::from_secs(11)
            ),
            HwmonWatchdogAction::StopWithFailure { .. }
        ));
        begin_hwmon_manual_restart(&mut wd).unwrap();
        wd.manual_restart_in_progress = false;
        wd.restart_count = 1;
        let resume = base + Duration::from_secs(20);
        accept_hwmon_sample(&mut wd, resume);
        for seconds in 1..=HWMON_STABLE_RUN.as_secs() {
            accept_hwmon_sample(&mut wd, resume + Duration::from_secs(seconds));
        }
        assert_eq!(wd.restart_count, 0);
        assert_eq!(wd.status, HwmonStatus::Ready);
    }

    #[test]
    fn fallback_network_throughput_normalizes_by_elapsed_time() {
        // 512 КБ за 2 секунды == 256 КБ/с
        let (rx, tx) = compute_throughput_kbps(512 * 1024, 128 * 1024, Duration::from_secs(2));
        assert!((rx - 256.0).abs() < 0.01, "Expected 256 KB/s, got {rx}");
        assert!((tx - 64.0).abs() < 0.01, "Expected 64 KB/s, got {tx}");

        // 1024 КБ за 500 мс == 2048 КБ/с
        let (rx_half, tx_half) =
            compute_throughput_kbps(1024 * 1024, 0, Duration::from_millis(500));
        assert!(
            (rx_half - 2048.0).abs() < 1.0,
            "Expected 2048 KB/s, got {rx_half}"
        );
        assert_eq!(tx_half, 0.0);

        // Нулевой / микроинтервал не приводит к делению на ноль и Infinity
        let (rx_zero, tx_zero) = compute_throughput_kbps(4096, 4096, Duration::from_millis(2));
        assert_eq!((rx_zero, tx_zero), (0.0, 0.0));
    }

    #[test]
    fn stability_reports_missing_rtt_and_needs_two_samples_for_jitter() {
        let lost = summarize_stability(&[], 30);
        assert_eq!(lost.loss_percent, 100.0);
        assert_eq!(
            (lost.min_ms, lost.avg_ms, lost.max_ms, lost.jitter_ms),
            (None, None, None, None)
        );

        let one = summarize_stability(&[21], 30);
        assert_eq!(one.avg_ms, Some(21.0));
        assert_eq!(one.jitter_ms, None);
        let stable = summarize_stability(&[21, 21], 2);
        assert_eq!(stable.jitter_ms, Some(0.0));
        let varied = summarize_stability(&[20, 24], 2);
        assert_eq!(varied.avg_ms, Some(22.0));
        assert_eq!(varied.jitter_ms, Some(2.0));
    }

    #[test]
    fn udp_dns_benchmark_rejects_unrelated_and_truncated_replies() {
        let query = build_dns_query_packet(0x1234, "google.com");
        let mut response = query.clone();
        response[2] = 0x81;
        response[3] = 0x80;
        assert!(is_valid_dns_response(&response, &query));
        assert!(!is_valid_dns_response(&response[..12], &query));

        response[13] = b'x';
        assert!(!is_valid_dns_response(&response, &query));
        response[13] = b'G';
        assert!(is_valid_dns_response(&response, &query));
        response[2] |= 0x02;
        assert!(!is_valid_dns_response(&response, &query));
    }

    #[test]
    fn udp_dns_benchmark_sends_valid_rfc1035_query_and_validates_response() {
        let srv = UdpSocket::bind("127.0.0.1:0").expect("bind mock dns udp");
        let srv_addr = srv.local_addr().unwrap();
        let _ = srv.set_read_timeout(Some(Duration::from_secs(2)));

        let handle = std::thread::spawn(move || {
            let mut req = [0u8; 512];
            let (len, peer) = srv.recv_from(&mut req).expect("recv dns query");
            assert!(len > 12);
            // Проверяем флаг RD=1 и QDCOUNT=1
            assert_eq!(req[4..6], [0, 1]);
            // Формируем минимальный валидный DNS-ответ с тем же TxID и QR=1, RCODE=0
            let mut resp = req[..len].to_vec();
            resp[2] = 0x81; // QR=1, RD=1
            resp[3] = 0x80; // RA=1, RCODE=0
            srv.send_to(&resp, peer).expect("send dns resp");
        });

        let latency = query_dns_udp_ms(srv_addr, "google.com", Duration::from_secs(2))
            .expect("UDP DNS query against local mock server must succeed");
        assert!(latency >= 1);
        handle.join().unwrap();
    }
}
