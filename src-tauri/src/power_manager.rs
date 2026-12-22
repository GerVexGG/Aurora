use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
#[cfg(test)]
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

#[cfg(target_os = "windows")]
use std::os::windows::process::CommandExt;

#[cfg(target_os = "windows")]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
#[cfg(target_os = "windows")]
const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
#[cfg(target_os = "windows")]
const DETACHED_PROCESS: u32 = 0x0000_0008;

const MAX_TIMER_SECONDS: u64 = 315_360_000; // Максимум Windows shutdown /t (10 лет)

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PowerTimerAction {
    Shutdown,
    Restart,
    Sleep,
}

impl PowerTimerAction {
    pub fn parse(raw: &str) -> Result<Self, String> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "shutdown" => Ok(Self::Shutdown),
            "restart" => Ok(Self::Restart),
            "sleep" => Ok(Self::Sleep),
            other => Err(format!("Неизвестный режим таймера питания: {other}")),
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct PersistedPowerTimer {
    pub timer_id: String,
    pub action: PowerTimerAction,
    pub start_time_ms: u64,
    pub end_time_ms: u64,
    pub total_seconds: u64,
    #[serde(default)]
    pub worker_pid: Option<u32>,
    #[serde(default)]
    pub worker_start_time: Option<u64>,
    #[serde(default)]
    owned_worker: bool,
    #[serde(default)]
    staged_worker: bool,
    #[serde(default)]
    deadline_tick_ms: Option<u64>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct PowerTimerState {
    pub timer_id: String,
    pub action: PowerTimerAction,
    pub start_time_ms: u64,
    pub end_time_ms: u64,
    pub total_seconds: u64,
    pub remaining_seconds: u64,
    pub restart: bool,
    pub sleep: bool,
}

impl PersistedPowerTimer {
    fn to_public_state(&self, now_ms: u64, tick_ms: u64) -> PowerTimerState {
        let diff_ms = self.deadline_tick_ms.map_or_else(
            || self.end_time_ms.saturating_sub(now_ms),
            |deadline| deadline.saturating_sub(tick_ms),
        );
        let remaining_seconds = if diff_ms == 0 {
            0
        } else {
            ((diff_ms.saturating_add(999)) / 1000).max(1)
        };
        PowerTimerState {
            timer_id: self.timer_id.clone(),
            action: self.action,
            start_time_ms: self.start_time_ms,
            end_time_ms: self.end_time_ms,
            total_seconds: self.total_seconds,
            remaining_seconds,
            restart: self.action == PowerTimerAction::Restart,
            sleep: self.action == PowerTimerAction::Sleep,
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum WorkerStatus {
    Running,
    Finished,
    Unavailable,
}

pub struct PendingWorker {
    pid: u32,
    creation_ticks: u64,
    arm: Box<dyn FnOnce() -> Result<(), String>>,
}

pub trait PowerSystemOps: Send + Sync {
    fn now_ms(&self) -> u64;
    fn tick_ms(&self) -> u64;
    fn spawn_worker(
        &self,
        seconds: u64,
        action: PowerTimerAction,
        marker: &str,
        operation_lock: &Path,
    ) -> Result<PendingWorker, String>;
    fn worker_status(&self, pid: u32, expected_start_time: Option<u64>) -> WorkerStatus;
    fn terminate_worker(&self, record: &PersistedPowerTimer) -> Result<(), String>;
    fn execute_immediate(&self, action: &str) -> Result<(), String>;
}

pub struct WindowsPowerOps;

impl WindowsPowerOps {
    fn run_command(program: &str, args: &[&str]) -> std::io::Result<std::process::Output> {
        let mut cmd = crate::windows_host::system_command(program);
        cmd.args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        #[cfg(target_os = "windows")]
        cmd.creation_flags(CREATE_NO_WINDOW);
        cmd.output()
    }
}

#[cfg(target_os = "windows")]
mod win_proc_ffi {
    use super::WorkerStatus;
    use std::ffi::c_void;

    pub type Handle = *mut c_void;
    pub const PROCESS_TERMINATE: u32 = 0x0001;
    pub const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
    pub const STILL_ACTIVE: u32 = 259;
    const SYNCHRONIZE: u32 = 0x0010_0000;

    #[repr(C)]
    #[derive(Copy, Clone, Default)]
    #[allow(non_snake_case)]
    pub struct FILETIME {
        pub dwLowDateTime: u32,
        pub dwHighDateTime: u32,
    }

    pub struct ScopedHandle(pub Handle);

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
        pub fn GetExitCodeProcess(handle: Handle, exit_code: *mut u32) -> i32;
        pub fn GetTickCount64() -> u64;
        pub fn WaitForSingleObject(handle: Handle, milliseconds: u32) -> u32;
    }

    pub fn query_process_start_time_by_handle(handle: Handle) -> Option<u64> {
        let mut creation = FILETIME::default();
        let mut exit = FILETIME::default();
        let mut kernel = FILETIME::default();
        let mut user = FILETIME::default();
        let ok = unsafe {
            GetProcessTimes(
                handle,
                &mut creation as *mut FILETIME,
                &mut exit as *mut FILETIME,
                &mut kernel as *mut FILETIME,
                &mut user as *mut FILETIME,
            )
        };
        if ok == 0 {
            None
        } else {
            Some((u64::from(creation.dwHighDateTime) << 32) | u64::from(creation.dwLowDateTime))
        }
    }

    pub fn worker_status(pid: u32, expected_start_time: Option<u64>) -> WorkerStatus {
        let raw = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
        if raw.is_null() {
            return if std::io::Error::last_os_error().raw_os_error() == Some(87) {
                WorkerStatus::Finished
            } else {
                WorkerStatus::Unavailable
            };
        }
        let handle = ScopedHandle(raw);
        let mut exit_code: u32 = 0;
        if unsafe { GetExitCodeProcess(handle.0, &mut exit_code as *mut u32) } == 0 {
            return WorkerStatus::Unavailable;
        }
        if exit_code != STILL_ACTIVE {
            return WorkerStatus::Finished;
        }
        match (
            expected_start_time,
            query_process_start_time_by_handle(handle.0),
        ) {
            (Some(expected), Some(actual)) if expected == actual => WorkerStatus::Running,
            (Some(_), Some(_)) => WorkerStatus::Finished,
            _ => WorkerStatus::Unavailable,
        }
    }

    pub fn terminate_pid_with_start(
        pid: u32,
        expected_start_time: Option<u64>,
        expected_command: &str,
    ) -> Result<(), String> {
        let raw = unsafe {
            OpenProcess(
                PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_TERMINATE | SYNCHRONIZE,
                0,
                pid,
            )
        };
        if raw.is_null() {
            let error = std::io::Error::last_os_error();
            if error.raw_os_error() == Some(87) {
                return Ok(());
            }
            return Err(format!(
                "Не удалось открыть фоновый процесс таймера сна (PID {pid}): {}",
                std::io::Error::last_os_error()
            ));
        }
        let handle = ScopedHandle(raw);

        let mut exit_code: u32 = 0;
        if unsafe { GetExitCodeProcess(handle.0, &mut exit_code as *mut u32) } != 0
            && exit_code != STILL_ACTIVE
        {
            return Ok(());
        }

        if expected_start_time.is_none()
            || query_process_start_time_by_handle(handle.0) != expected_start_time
        {
            return Err("Идентичность процесса таймера не подтверждена".into());
        }

        let expected_exe = crate::windows_host::system_path("powershell")
            .ok_or("Системный Windows PowerShell недоступен")?;
        let reported_exe = crate::win_process_ffi::query_handle_image_path(handle.0);
        if !reported_exe.is_some_and(|path| {
            path.eq_ignore_ascii_case(&expected_exe.to_string_lossy().replace('/', "\\"))
        }) {
            return Err("Процесс по этому PID не принадлежит таймеру AURORA".into());
        }
        let mut snapshot = sysinfo::System::new();
        let key = sysinfo::Pid::from_u32(pid);
        snapshot.refresh_processes_specifics(
            sysinfo::ProcessesToUpdate::Some(&[key]),
            true,
            sysinfo::ProcessRefreshKind::nothing().with_cmd(sysinfo::UpdateKind::Always),
        );
        let matches = snapshot.process(key).is_some_and(|process| {
            let args = process.cmd();
            args.len() >= 3
                && args[args.len() - 2] == "-Command"
                && args[args.len() - 1] == expected_command
        });
        if !matches {
            return Err("Команда запущенного процесса не совпадает с таймером AURORA".into());
        }

        let term_ok = unsafe { TerminateProcess(handle.0, 1) };
        if term_ok == 0 {
            let mut after_exit: u32 = 0;
            if unsafe { GetExitCodeProcess(handle.0, &mut after_exit as *mut u32) } != 0
                && after_exit != STILL_ACTIVE
            {
                return Ok(());
            }
            return Err(format!(
                "Не удалось остановить фоновый процесс таймера сна (PID {pid}): {}",
                std::io::Error::last_os_error()
            ));
        }

        if unsafe { WaitForSingleObject(handle.0, 1500) } != 0 {
            return Err("Остановка фонового таймера ещё не подтверждена".into());
        }
        Ok(())
    }
}

fn worker_command(
    seconds: u64,
    action: PowerTimerAction,
    marker: &str,
    staged: bool,
) -> Result<String, String> {
    if marker.len() != 26
        || !marker
            .bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
    {
        return Err("Некорректная метка фонового таймера".into());
    }
    let (program, args) = match action {
        PowerTimerAction::Shutdown => ("shutdown", "/s /t 0"),
        PowerTimerAction::Restart => ("shutdown", "/r /t 0"),
        PowerTimerAction::Sleep => ("rundll32", "powrprof.dll,SetSuspendState 0,1,0"),
    };
    #[cfg(windows)]
    let image = crate::windows_host::system_path(program)
        .ok_or_else(|| "Системная утилита питания недоступна".to_string())?;
    #[cfg(not(windows))]
    let image = PathBuf::from(program);
    let quoted = image.to_string_lossy().replace('\'', "''");
    let gate = if staged {
        "$ErrorActionPreference = 'Stop'; if ([Console]::Read() -ne 65) { exit 1 }; "
    } else {
        ""
    };
    // Hold the same first-byte file lock as the manager until process exit.
    // A cancel that owns the lock cannot race a worker submitting the action.
    let commit = if staged {
        "$commit = [IO.File]::Open($env:AURORA_POWER_LOCK, 'Open', 'ReadWrite', 'ReadWrite'); $budget = [Diagnostics.Stopwatch]::StartNew(); while ($true) { try { $commit.Lock(0, 1); break } catch [IO.IOException] { if ($budget.ElapsedMilliseconds -ge 10000) { exit 2 }; Start-Sleep -Milliseconds 40 } }; "
    } else {
        ""
    };
    Ok(format!(
        "{gate}Start-Sleep -Seconds {seconds}; {commit}Start-Process -FilePath '{quoted}' -ArgumentList '{args}' -WindowStyle Hidden # AURORA {marker}"
    ))
}

impl PowerSystemOps for WindowsPowerOps {
    fn now_ms(&self) -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0)
    }

    fn tick_ms(&self) -> u64 {
        #[cfg(windows)]
        {
            unsafe { win_proc_ffi::GetTickCount64() }
        }
        #[cfg(not(windows))]
        {
            0
        }
    }

    fn spawn_worker(
        &self,
        seconds: u64,
        action: PowerTimerAction,
        marker: &str,
        operation_lock: &Path,
    ) -> Result<PendingWorker, String> {
        let script = worker_command(seconds, action, marker, true)?;
        let mut cmd = crate::windows_host::system_command("powershell.exe");
        cmd.args([
            "-NoLogo",
            "-NoProfile",
            "-NonInteractive",
            "-WindowStyle",
            "Hidden",
            "-Command",
            &script,
        ])
        .env("AURORA_POWER_LOCK", operation_lock)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null());

        #[cfg(target_os = "windows")]
        cmd.creation_flags(CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP | DETACHED_PROCESS);

        let mut child = cmd
            .spawn()
            .map_err(|e| format!("Не удалось запустить системный таймер сна: {e}"))?;
        let pid = child.id();

        #[cfg(windows)]
        let start_time = {
            use std::os::windows::io::AsRawHandle;
            win_proc_ffi::query_process_start_time_by_handle(child.as_raw_handle())
        };
        #[cfg(not(windows))]
        let start_time: Option<u64> = None;
        let Some(start_time) = start_time else {
            let _ = child.kill();
            return Err("Не удалось подтвердить идентичность процесса таймера".into());
        };
        let mut gate = child
            .stdin
            .take()
            .ok_or("Нет канала подтверждения таймера")?;
        Ok(PendingWorker {
            pid,
            creation_ticks: start_time,
            arm: Box::new(move || {
                use std::io::Write;
                gate.write_all(b"A")
                    .map_err(|e| format!("Таймер не получил подтверждение: {e}"))
            }),
        })
    }

    fn worker_status(&self, pid: u32, expected_start_time: Option<u64>) -> WorkerStatus {
        #[cfg(target_os = "windows")]
        {
            win_proc_ffi::worker_status(pid, expected_start_time)
        }
        #[cfg(not(target_os = "windows"))]
        {
            let _ = (pid, expected_start_time);
            WorkerStatus::Unavailable
        }
    }

    fn terminate_worker(&self, record: &PersistedPowerTimer) -> Result<(), String> {
        #[cfg(windows)]
        {
            let pid = record
                .worker_pid
                .ok_or("Фоновый процесс таймера не записан")?;
            let proof = worker_command(
                record.total_seconds,
                record.action,
                &record.timer_id,
                record.staged_worker,
            )?;
            win_proc_ffi::terminate_pid_with_start(pid, record.worker_start_time, &proof)
        }
        #[cfg(not(windows))]
        {
            let _ = record;
            Ok(())
        }
    }

    fn execute_immediate(&self, action: &str) -> Result<(), String> {
        let output = match action {
            "shutdown" => Self::run_command("shutdown", &["/s", "/t", "0"]),
            "restart" => Self::run_command("shutdown", &["/r", "/t", "0"]),
            "sleep" => Self::run_command("rundll32.exe", &["powrprof.dll,SetSuspendState 0,1,0"]),
            "lock" => Self::run_command("rundll32.exe", &["user32.dll,LockWorkStation"]),
            other => return Err(format!("Неизвестное действие питания: {other}")),
        }
        .map_err(|err| format!("Не удалось выполнить действие питания: {err}"))?;

        if output.status.success() {
            Ok(())
        } else {
            let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
            Err(if stderr.is_empty() {
                format!(
                    "Действие питания завершилось с кодом {:?}",
                    output.status.code()
                )
            } else {
                stderr
            })
        }
    }
}

pub fn default_timer_state_path() -> PathBuf {
    if let Ok(appdata) = std::env::var("APPDATA") {
        if !appdata.trim().is_empty() {
            return PathBuf::from(appdata)
                .join("nexus")
                .join("power_timer.json");
        }
    }
    PathBuf::from("nexus-data").join("power_timer.json")
}

pub struct PowerTimerManager {
    state_path: PathBuf,
    ops: Arc<dyn PowerSystemOps>,
}

impl PowerTimerManager {
    pub fn new() -> Self {
        Self::with_path_and_ops(default_timer_state_path(), Arc::new(WindowsPowerOps))
    }

    pub fn with_path_and_ops(state_path: PathBuf, ops: Arc<dyn PowerSystemOps>) -> Self {
        Self { state_path, ops }
    }

    fn lock_path(&self) -> PathBuf {
        self.state_path.with_extension("lock")
    }

    fn guard(&self) -> Result<fs::File, String> {
        let parent = self
            .state_path
            .parent()
            .filter(|path| !path.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        fs::create_dir_all(parent)
            .map_err(|e| format!("Не удалось открыть каталог таймера: {e}"))?;
        let file = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(self.lock_path())
            .map_err(|e| format!("Не удалось открыть блокировку таймера: {e}"))?;
        file.try_lock()
            .map_err(|e| format!("Таймер сейчас проверяет другой экземпляр AURORA: {e}"))?;
        Ok(file)
    }

    fn load_persisted(&self) -> Result<Option<PersistedPowerTimer>, String> {
        use std::io::Read;
        let file = match fs::File::open(&self.state_path) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(format!("Не удалось прочитать состояние таймера: {error}")),
        };
        let mut bytes = Vec::new();
        file.take(4097)
            .read_to_end(&mut bytes)
            .map_err(|e| e.to_string())?;
        if bytes.len() > 4096 {
            return Err("Файл состояния таймера превышает допустимый размер".into());
        }
        serde_json::from_slice(&bytes)
            .map(Some)
            .map_err(|e| format!("Состояние таймера повреждено: {e}"))
    }

    fn write_persisted(&self, record: &PersistedPowerTimer) -> Result<(), String> {
        let bytes = serde_json::to_vec(record).map_err(|e| e.to_string())?;
        crate::aurora_core::atomic_file(&self.state_path, &bytes, true)
            .map_err(|e| format!("Не удалось сохранить таймер: {e}"))
    }

    fn remove_persisted_file(&self) -> Result<(), String> {
        match fs::remove_file(&self.state_path) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(format!(
                "Процесс таймера остановлен, но запись состояния не удалена: {error}"
            )),
        }
    }

    fn worker_status(&self, record: &PersistedPowerTimer) -> WorkerStatus {
        match (
            record.owned_worker,
            record.worker_pid,
            record.worker_start_time,
        ) {
            (true, Some(pid), Some(creation)) if pid != 0 && creation != 0 => {
                self.ops.worker_status(pid, Some(creation))
            }
            _ => WorkerStatus::Unavailable,
        }
    }

    fn cancel_locked(&self) -> Result<bool, String> {
        let Some(timer) = self.load_persisted()? else {
            return Ok(false);
        };
        match self.worker_status(&timer) {
            WorkerStatus::Finished => { self.remove_persisted_file()?; return Ok(false); }
            WorkerStatus::Running => self.ops.terminate_worker(&timer)?,
            WorkerStatus::Unavailable => return Err("Нельзя подтвердить владельца таймера. Запись сохранена; новое действие не запущено.".into()),
        }
        self.remove_persisted_file()?;
        Ok(true)
    }

    pub fn get_state(&self) -> Result<Option<PowerTimerState>, String> {
        let _guard = self.guard()?;
        let Some(record) = self.load_persisted()? else {
            return Ok(None);
        };
        if self.worker_status(&record) == WorkerStatus::Finished {
            self.remove_persisted_file()?;
            return Ok(None);
        }
        Ok(Some(
            record.to_public_state(self.ops.now_ms(), self.ops.tick_ms()),
        ))
    }

    pub fn schedule_timer(
        &self,
        seconds: u64,
        action: PowerTimerAction,
    ) -> Result<PowerTimerState, String> {
        if !(1..=MAX_TIMER_SECONDS).contains(&seconds) {
            return Err(format!(
                "Введите время таймера от 1 до {MAX_TIMER_SECONDS} сек."
            ));
        }
        let _guard = self.guard()?;
        self.cancel_locked()?;

        let timer_id = crate::drop_server::generate_secure_token()?;
        let start = self.ops.now_ms();
        let tick = self.ops.tick_ms();
        let worker = self
            .ops
            .spawn_worker(seconds, action, &timer_id, &self.lock_path())?;
        let duration = seconds * 1000;
        let record = PersistedPowerTimer {
            timer_id,
            action,
            start_time_ms: start,
            end_time_ms: start.saturating_add(duration),
            total_seconds: seconds,
            worker_pid: Some(worker.pid),
            worker_start_time: Some(worker.creation_ticks),
            owned_worker: true,
            staged_worker: true,
            deadline_tick_ms: Some(tick.saturating_add(duration)),
        };
        // Before publication, dropping the unarmed worker closes its stdin.
        // If the application exits in this interval, the worker receives EOF and exits.
        self.write_persisted(&record)?;
        (worker.arm)()?;
        Ok(record.to_public_state(start, tick))
    }

    pub fn cancel_timer(&self) -> Result<(), String> {
        let _guard = self.guard()?;
        if self.cancel_locked()? {
            Ok(())
        } else {
            Err("Действующий таймер не найден. Подтверждённой отмены не было.".into())
        }
    }

    pub fn execute_immediate_action(&self, action: &str) -> Result<(), String> {
        let normalized = action.trim().to_ascii_lowercase();
        match normalized.as_str() {
            "shutdown" | "restart" | "sleep" => {
                let _guard = self.guard()?;
                self.cancel_locked()?;
                self.ops.execute_immediate(&normalized)
            }
            "lock" => self.ops.execute_immediate("lock"),
            _ => Err("Неизвестное действие питания".to_string()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;
    use std::sync::atomic::{AtomicU64, Ordering};

    struct MockPowerOps {
        now: AtomicU64,
        tick: AtomicU64,
        next_pid: AtomicU64,
        calls: Mutex<Vec<String>>,
        alive_workers: Arc<Mutex<HashSet<u32>>>,
        fail_terminate: Mutex<bool>,
        obstruct_publish: Mutex<Option<PathBuf>>,
    }

    impl MockPowerOps {
        fn new(initial_now_ms: u64) -> Self {
            Self {
                now: AtomicU64::new(initial_now_ms),
                tick: AtomicU64::new(100_000),
                next_pid: AtomicU64::new(40_000),
                calls: Mutex::new(Vec::new()),
                alive_workers: Arc::new(Mutex::new(HashSet::new())),
                fail_terminate: Mutex::new(false),
                obstruct_publish: Mutex::new(None),
            }
        }

        fn advance_ms(&self, delta_ms: u64) {
            self.now.fetch_add(delta_ms, Ordering::SeqCst);
            self.tick.fetch_add(delta_ms, Ordering::SeqCst);
        }

        fn take_calls(&self) -> Vec<String> {
            let mut g = self.calls.lock().unwrap();
            std::mem::take(&mut *g)
        }
    }

    impl PowerSystemOps for MockPowerOps {
        fn now_ms(&self) -> u64 {
            self.now.load(Ordering::SeqCst)
        }

        fn tick_ms(&self) -> u64 {
            self.tick.load(Ordering::SeqCst)
        }

        fn spawn_worker(
            &self,
            seconds: u64,
            action: PowerTimerAction,
            _marker: &str,
            _operation_lock: &Path,
        ) -> Result<PendingWorker, String> {
            let pid = self.next_pid.fetch_add(1, Ordering::SeqCst) as u32;
            if let Some(path) = self.obstruct_publish.lock().unwrap().take() {
                fs::create_dir(path).unwrap();
            }
            let alive = self.alive_workers.clone();
            self.calls
                .lock()
                .unwrap()
                .push(format!("spawn_worker({seconds}, {action:?}) -> {pid}"));
            Ok(PendingWorker {
                pid,
                creation_ticks: 1_700_000_000,
                arm: Box::new(move || {
                    alive.lock().unwrap().insert(pid);
                    Ok(())
                }),
            })
        }

        fn worker_status(&self, pid: u32, _expected_start_time: Option<u64>) -> WorkerStatus {
            if self.alive_workers.lock().unwrap().contains(&pid) {
                WorkerStatus::Running
            } else {
                WorkerStatus::Finished
            }
        }

        fn terminate_worker(&self, record: &PersistedPowerTimer) -> Result<(), String> {
            let pid = record.worker_pid.unwrap();
            if *self.fail_terminate.lock().unwrap() {
                return Err("mock terminate failure".into());
            }
            self.alive_workers.lock().unwrap().remove(&pid);
            self.calls
                .lock()
                .unwrap()
                .push(format!("terminate_worker({pid})"));
            Ok(())
        }

        fn execute_immediate(&self, action: &str) -> Result<(), String> {
            self.calls
                .lock()
                .unwrap()
                .push(format!("execute_immediate({action})"));
            Ok(())
        }
    }

    struct TempStateDir(PathBuf);

    impl TempStateDir {
        fn new(tag: &str) -> Self {
            let dir = std::env::temp_dir().join(format!(
                "nexus_power_test_{tag}_{}_{}",
                std::process::id(),
                SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_nanos()
            ));
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
    }

    impl Drop for TempStateDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn power_timer_lifecycle_persists_restores_replaces_and_cancels() {
        let dir = TempStateDir::new("lifecycle");
        let path = dir.0.join("power_timer.json");
        let ops = Arc::new(MockPowerOps::new(1_700_000_000_000));

        // 1. Запускаем таймер сна и проверяем сохранённый state + живого воркера
        let mgr1 = PowerTimerManager::with_path_and_ops(path.clone(), ops.clone());
        let sleep_state = mgr1.schedule_timer(600, PowerTimerAction::Sleep).unwrap();
        assert_eq!(sleep_state.action, PowerTimerAction::Sleep);
        assert!(sleep_state.sleep);
        assert!(!sleep_state.restart);
        assert_eq!(sleep_state.remaining_seconds, 600);
        assert!(path.exists(), "power_timer.json must persist on disk");
        let sleep_pid = ops
            .alive_workers
            .lock()
            .unwrap()
            .iter()
            .copied()
            .next()
            .expect("sleep worker pid recorded");

        // 2. Имитация полного выхода и повторного запуска NEXUS спустя 120 секунд
        drop(mgr1);
        ops.advance_ms(120_000);
        let mgr2 = PowerTimerManager::with_path_and_ops(path.clone(), ops.clone());
        let restored = mgr2
            .get_state()
            .unwrap()
            .expect("timer must be restored from backend disk state after restart");
        assert_eq!(restored.timer_id, sleep_state.timer_id);
        assert_eq!(restored.action, PowerTimerAction::Sleep);
        assert_eq!(restored.remaining_seconds, 480);

        // 3. Повторное создание таймера (перезагрузка) должно завершить воркер сна и заменить расписание
        let _ = ops.take_calls();
        let restart_state = mgr2.schedule_timer(300, PowerTimerAction::Restart).unwrap();
        assert_eq!(restart_state.action, PowerTimerAction::Restart);
        assert!(restart_state.restart);
        assert_eq!(
            ops.worker_status(sleep_pid, Some(1_700_000_000)),
            WorkerStatus::Finished
        );
        let calls = ops.take_calls();
        assert!(calls.contains(&format!("terminate_worker({sleep_pid})")));
        assert!(
            calls
                .iter()
                .any(|call| call.starts_with("spawn_worker(300, Restart)"))
        );

        // 4. Отмена сбоем не должна очищать состояние при неудаче системной отмены
        *ops.fail_terminate.lock().unwrap() = true;
        assert!(mgr2.cancel_timer().is_err());
        assert!(mgr2.get_state().unwrap().is_some());
        *ops.fail_terminate.lock().unwrap() = false;

        // 5. Успешная отмена очищает и память, и файл
        mgr2.cancel_timer().unwrap();
        assert!(mgr2.get_state().unwrap().is_none());
        assert!(!path.exists());

        // 6. Истёкший таймер автоматически очищается при чтении/старте
        let _ = mgr2.schedule_timer(30, PowerTimerAction::Shutdown).unwrap();
        ops.advance_ms(31_000);
        ops.alive_workers.lock().unwrap().clear();
        let mgr3 = PowerTimerManager::with_path_and_ops(path.clone(), ops.clone());
        assert!(mgr3.get_state().unwrap().is_none());
        assert!(mgr3.cancel_timer().is_err());
        assert!(!path.exists());
    }

    #[test]
    fn power_timer_keeps_ownership_across_clock_jumps_and_instances() {
        let dir = TempStateDir::new("clock");
        let path = dir.0.join("power_timer.json");
        let ops = Arc::new(MockPowerOps::new(1_700_000_000_000));
        let a = PowerTimerManager::with_path_and_ops(path.clone(), ops.clone());
        let b = PowerTimerManager::with_path_and_ops(path, ops.clone());
        let first = a.schedule_timer(60, PowerTimerAction::Sleep).unwrap();
        for now in [0, 9_000_000_000_000] {
            ops.now.store(now, Ordering::SeqCst);
            assert_eq!(b.get_state().unwrap().unwrap().timer_id, first.timer_id);
            assert_eq!(b.get_state().unwrap().unwrap().remaining_seconds, 60);
        }
        let guard = a.guard().unwrap();
        assert!(b.schedule_timer(61, PowerTimerAction::Restart).is_err());
        assert_eq!(ops.alive_workers.lock().unwrap().len(), 1);
        drop(guard);
        b.schedule_timer(61, PowerTimerAction::Restart).unwrap();
        assert_eq!(ops.alive_workers.lock().unwrap().len(), 1);
    }

    #[test]
    fn power_timer_never_arms_when_publication_fails() {
        let dir = TempStateDir::new("write_failure");
        let path = dir.0.join("power_timer.json");
        let ops = Arc::new(MockPowerOps::new(1_700_000_000_000));
        *ops.obstruct_publish.lock().unwrap() = Some(path.clone());
        let manager = PowerTimerManager::with_path_and_ops(path, ops.clone());
        assert!(manager.schedule_timer(60, PowerTimerAction::Sleep).is_err());
        assert!(ops.alive_workers.lock().unwrap().is_empty());
    }

    #[test]
    fn power_immediate_actions_coordinate_with_active_schedule() {
        let dir = TempStateDir::new("immediate");
        let path = dir.0.join("power_timer.json");
        let ops = Arc::new(MockPowerOps::new(1_700_000_500_000));
        let mgr = PowerTimerManager::with_path_and_ops(path.clone(), ops.clone());

        // Блокировка экрана не должна отменять запланированное действие
        mgr.schedule_timer(600, PowerTimerAction::Shutdown).unwrap();
        let _ = ops.take_calls();
        mgr.execute_immediate_action("lock").unwrap();
        let lock_calls = ops.take_calls();
        assert_eq!(lock_calls, vec!["execute_immediate(lock)"]);
        assert!(
            mgr.get_state().unwrap().is_some(),
            "lock must keep active power timer intact"
        );

        // Немедленный сон отменяет конфликтующее расписание выключения/перезагрузки
        mgr.execute_immediate_action("sleep").unwrap();
        let sleep_calls = ops.take_calls();
        assert!(
            sleep_calls
                .iter()
                .any(|call| call.starts_with("terminate_worker("))
        );
        assert!(sleep_calls.contains(&"execute_immediate(sleep)".to_string()));
        assert!(mgr.get_state().unwrap().is_none());

        // Немедленное выключение / перезагрузка отменяют запланированный таймер сна
        mgr.schedule_timer(900, PowerTimerAction::Sleep).unwrap();
        let sleep_pid = *ops.alive_workers.lock().unwrap().iter().next().unwrap();
        let _ = ops.take_calls();
        mgr.execute_immediate_action("shutdown").unwrap();
        let shutdown_calls = ops.take_calls();
        assert!(shutdown_calls.contains(&format!("terminate_worker({sleep_pid})")));
        assert!(shutdown_calls.contains(&"execute_immediate(shutdown)".to_string()));
        assert!(mgr.get_state().unwrap().is_none());

        mgr.schedule_timer(900, PowerTimerAction::Shutdown).unwrap();
        let _ = ops.take_calls();
        mgr.execute_immediate_action("restart").unwrap();
        let restart_calls = ops.take_calls();
        assert!(
            restart_calls
                .iter()
                .any(|call| call.starts_with("terminate_worker("))
        );
        assert!(restart_calls.contains(&"execute_immediate(restart)".to_string()));
        assert!(mgr.get_state().unwrap().is_none());
    }
}
