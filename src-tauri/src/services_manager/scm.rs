use super::{check, error};
use crate::aurora_core::{
    contracts::{Category, Error},
    operations::Ticket,
};
use serde::Serialize;
use std::{mem::size_of, path::PathBuf, time::Instant};
use windows::{
    Win32::System::Services::*,
    core::{PCWSTR, PWSTR},
};

pub(super) struct Handle(SC_HANDLE);
impl Drop for Handle {
    fn drop(&mut self) {
        let _ = unsafe { CloseServiceHandle(self.0) };
    }
}
fn win(e: windows::core::Error) -> Error {
    let code = e.code().0 & 0xffff;
    Error::io("services", &std::io::Error::from_raw_os_error(code))
}
pub(super) fn manager(enumerate: bool) -> Result<Handle, Error> {
    let access = SC_MANAGER_CONNECT
        | if enumerate {
            SC_MANAGER_ENUMERATE_SERVICE
        } else {
            0
        };
    unsafe { OpenSCManagerW(PCWSTR::null(), PCWSTR::null(), access) }
        .map(Handle)
        .map_err(win)
}
fn open(manager: &Handle, name: &str, rights: u32) -> Result<Handle, Error> {
    let wide: Vec<u16> = name.encode_utf16().chain([0]).collect();
    unsafe { OpenServiceW(manager.0, PCWSTR(wide.as_ptr()), rights) }
        .map(Handle)
        .map_err(win)
}

// SCM stores aligned structures followed by UTF-16 strings in the same buffer.
struct Buffer(Vec<usize>);
impl Buffer {
    fn new(bytes: usize) -> Self {
        Self(vec![0; bytes.div_ceil(size_of::<usize>())])
    }
    fn bytes(&mut self) -> &mut [u8] {
        unsafe {
            std::slice::from_raw_parts_mut(
                self.0.as_mut_ptr().cast(),
                self.0.len() * size_of::<usize>(),
            )
        }
    }
    fn values<T>(&self, ptr: *const T, count: usize) -> Option<&[T]> {
        let base = self.0.as_ptr() as usize;
        let addr = ptr as usize;
        let end = addr.checked_add(count.checked_mul(size_of::<T>())?)?;
        if ptr.is_null()
            || !addr.is_multiple_of(std::mem::align_of::<T>())
            || addr < base
            || end > base + self.0.len() * size_of::<usize>()
        {
            return None;
        }
        Some(unsafe { std::slice::from_raw_parts(ptr, count) })
    }
    fn head<T>(&self) -> &T {
        &self
            .values::<T>(self.0.as_ptr().cast(), 1)
            .expect("SCM buffer sized for header")[0]
    }
    fn wide(&self, ptr: PWSTR) -> Option<&[u16]> {
        let remaining = (self.0.as_ptr() as usize + self.0.len() * size_of::<usize>())
            .checked_sub(ptr.0 as usize)?;
        self.values(ptr.0, (remaining / 2).min(8192))
    }
    fn text(&self, ptr: PWSTR) -> Option<String> {
        let s = self.wide(ptr)?;
        let end = s.iter().position(|x| *x == 0)?;
        (end > 0).then(|| String::from_utf16_lossy(&s[..end]))
    }
    fn multi(&self, ptr: PWSTR) -> Vec<String> {
        self.wide(ptr)
            .map(|s| {
                s.split(|x| *x == 0)
                    .take_while(|s| !s.is_empty())
                    .take(128)
                    .map(String::from_utf16_lossy)
                    .collect()
            })
            .unwrap_or_default()
    }
}
#[derive(Clone, Serialize)]
pub(crate) struct Row {
    pub name: String,
    pub display: String,
    pub description: Option<String>,
    pub service_type: u32,
    pub state: u32,
    pub start: Option<u32>,
    pub delayed: Option<bool>,
    pub pid: Option<u32>,
    pub exit: u32,
    pub specific: u32,
    pub accepted: u32,
    pub observed_ms: u64,
    pub checkpoint: u32,
    pub wait_hint: u32,
    pub driver: bool,
    pub user: bool,
    pub config_error: Option<String>,
}
impl Row {
    pub(super) fn new(name: String, display: String, s: &SERVICE_STATUS_PROCESS) -> Self {
        Self {
            name,
            display,
            description: None,
            service_type: s.dwServiceType.0,
            state: s.dwCurrentState.0,
            start: None,
            delayed: None,
            pid: (s.dwProcessId > 0 && matches!(s.dwCurrentState.0, 4..=7))
                .then_some(s.dwProcessId),
            exit: s.dwWin32ExitCode,
            specific: s.dwServiceSpecificExitCode,
            accepted: s.dwControlsAccepted,
            observed_ms: crate::aurora_core::contracts::now(),
            checkpoint: s.dwCheckPoint,
            wait_hint: s.dwWaitHint,
            driver: s.dwServiceType.0 & SERVICE_DRIVER.0 != 0,
            user: s.dwServiceType.0 & 0xc0 != 0,
            config_error: None,
        }
    }
}
#[derive(Clone, Serialize)]
pub(crate) struct Config {
    pub path: Option<PathBuf>,
    pub dll: Option<PathBuf>,
    pub account: Option<String>,
    pub dependencies: Vec<String>,
    pub group: Option<String>,
    pub delayed: Option<bool>,
    pub sid: Option<u32>,
    pub triggers: Option<u32>,
    pub privileges: Option<Vec<String>>,
    pub recovery: Option<Vec<(u32, u32)>>,
    pub reset_seconds: Option<u32>,
    pub recovery_non_crash: Option<bool>,
}
pub(super) fn local_path(value: &str) -> Option<PathBuf> {
    use std::path::{Component, Prefix};
    let value = crate::expand_environment_path(value);
    let value = value.trim();
    let value = value.strip_prefix(r"\??\").unwrap_or(value);
    let system = crate::windows_host::windows_directory()?;
    let path = if value
        .get(..12)
        .is_some_and(|s| s.eq_ignore_ascii_case(r"\SystemRoot\"))
    {
        system.join(&value[12..])
    } else if value
        .get(..9)
        .is_some_and(|s| s.eq_ignore_ascii_case(r"System32\"))
    {
        system.join(value)
    } else {
        PathBuf::from(value)
    };
    let raw = path.to_str()?;
    if raw.len() > 4096
        || raw.contains(['"', '%', '?', '*', '<', '>', '|'])
        || raw.chars().any(char::is_control)
        || raw.split(['\\', '/']).any(|s| matches!(s, "." | ".."))
    {
        return None;
    }
    let mut components = path.components();
    if !matches!(components.next(),Some(Component::Prefix(p)) if matches!(p.kind(),Prefix::Disk(_))) ||
        components.next()!=Some(Component::RootDir) ||
        !components.clone().next().is_some_and(|c|matches!(c,Component::Normal(_))) ||
        components.any(|p|!matches!(p,Component::Normal(n) if !n.to_string_lossy().contains(':') && !n.to_string_lossy().ends_with(['.',' ']))) {return None;}
    Some(path)
}
fn image(value: &str) -> Option<PathBuf> {
    let value = value.trim();
    if let Some(quoted) = value.strip_prefix('"') {
        return local_path(quoted.split_once('"')?.0);
    }
    let lower = value.to_ascii_lowercase();
    let end = [".exe", ".sys", ".dll"]
        .iter()
        .filter_map(|ext| {
            lower
                .match_indices(ext)
                .map(|(i, _)| i + ext.len())
                .find(|&i| {
                    value.get(i..).is_some_and(|suffix| {
                        suffix.is_empty() || suffix.starts_with(char::is_whitespace)
                    })
                })
        })
        .min()?;
    let path = &value[..end];
    // Unquoted paths with intermediate spaces are ambiguous under CreateProcess.
    if path.contains(char::is_whitespace) {
        return None;
    }
    local_path(path)
}
fn service_dll(name: &str) -> Option<PathBuf> {
    use winreg::{RegKey, enums::HKEY_LOCAL_MACHINE};
    if name.contains(['\\', '/']) {
        return None;
    }
    let key = RegKey::predef(HKEY_LOCAL_MACHINE)
        .open_subkey(format!(
            r"SYSTEM\CurrentControlSet\Services\{name}\Parameters"
        ))
        .ok()?;
    local_path(
        key.get_value::<String, _>("ServiceDll")
            .ok()?
            .trim_matches('"'),
    )
}
fn base(h: &Handle) -> Result<Buffer, Error> {
    let mut needed = 0;
    let _ = unsafe { QueryServiceConfigW(h.0, None, 0, &mut needed) };
    if !(size_of::<QUERY_SERVICE_CONFIGW>() as u32..=8192).contains(&needed) {
        return Err(error(
            "service_config_unavailable",
            Category::DependencyUnavailable,
            "SCM не вернул конфигурацию.",
        ));
    }
    let mut data = Buffer::new(needed as usize);
    unsafe { QueryServiceConfigW(h.0, Some(data.0.as_mut_ptr().cast()), needed, &mut needed) }
        .map_err(win)?;
    Ok(data)
}
fn extra(h: &Handle, level: SERVICE_CONFIG) -> Option<Buffer> {
    let mut needed = 0;
    let _ = unsafe { QueryServiceConfig2W(h.0, level, None, &mut needed) };
    if !(1..=65536).contains(&needed) {
        return None;
    }
    let mut data = Buffer::new(needed as usize);
    unsafe { QueryServiceConfig2W(h.0, level, Some(data.bytes()), &mut needed) }.ok()?;
    Some(data)
}
fn annotate(h: &Handle, row: &mut Row) -> Result<Buffer, Error> {
    let b = base(h)?;
    row.start = Some(b.head::<QUERY_SERVICE_CONFIGW>().dwStartType.0);
    row.description = extra(h, SERVICE_CONFIG_DESCRIPTION)
        .and_then(|data| data.text(data.head::<SERVICE_DESCRIPTIONW>().lpDescription));
    row.delayed = extra(h, SERVICE_CONFIG_DELAYED_AUTO_START_INFO).map(|b| {
        b.head::<SERVICE_DELAYED_AUTO_START_INFO>()
            .fDelayedAutostart
            .as_bool()
    });
    Ok(b)
}
pub(super) fn target_paths(manager: &Handle, name: &str) -> Result<[Option<PathBuf>; 2], Error> {
    let h = open(manager, name, SERVICE_QUERY_CONFIG)?;
    let b = base(&h)?;
    let c = b.head::<QUERY_SERVICE_CONFIGW>();
    Ok([
        service_dll(name),
        b.text(c.lpBinaryPathName).as_deref().and_then(image),
    ])
}

pub(super) fn config(manager: &Handle, row: &mut Row, extended: bool) -> Result<Config, Error> {
    let h = open(manager, &row.name, SERVICE_QUERY_CONFIG)?;
    let b = annotate(&h, row)?;
    let c = b.head::<QUERY_SERVICE_CONFIGW>();
    let mut config = Config {
        path: b.text(c.lpBinaryPathName).as_deref().and_then(image),
        dll: extended.then(|| service_dll(&row.name)).flatten(),
        account: b.text(c.lpServiceStartName),
        dependencies: b.multi(c.lpDependencies),
        group: b.text(c.lpLoadOrderGroup),
        delayed: row.delayed,
        sid: None,
        triggers: None,
        privileges: None,
        recovery: None,
        reset_seconds: None,
        recovery_non_crash: None,
    };
    if extended {
        config.sid = extra(&h, SERVICE_CONFIG_SERVICE_SID_INFO)
            .map(|b| b.head::<SERVICE_SID_INFO>().dwServiceSidType);
        config.triggers = extra(&h, SERVICE_CONFIG_TRIGGER_INFO)
            .map(|b| b.head::<SERVICE_TRIGGER_INFO>().cTriggers);
        config.privileges = extra(&h, SERVICE_CONFIG_REQUIRED_PRIVILEGES_INFO).map(|b| {
            b.multi(
                b.head::<SERVICE_REQUIRED_PRIVILEGES_INFOW>()
                    .pmszRequiredPrivileges,
            )
        });
        if let Some(data) = extra(&h, SERVICE_CONFIG_FAILURE_ACTIONS) {
            let a = data.head::<SERVICE_FAILURE_ACTIONSW>();
            config.reset_seconds = Some(a.dwResetPeriod);
            config.recovery = if a.cActions == 0 {
                Some(vec![])
            } else {
                data.values(a.lpsaActions, a.cActions.min(32) as usize)
                    .map(|s| s.iter().map(|x| (x.Type.0 as u32, x.Delay)).collect())
            };
        }
        config.recovery_non_crash = extra(&h, SERVICE_CONFIG_FAILURE_ACTIONS_FLAG).map(|b| {
            b.head::<SERVICE_FAILURE_ACTIONS_FLAG>()
                .fFailureActionsOnNonCrashFailures
                .as_bool()
        });
    }
    Ok(config)
}
pub(super) fn status(manager: &Handle, row: &Row) -> Result<Row, Error> {
    let h = open(manager, &row.name, SERVICE_QUERY_STATUS)?;
    let mut buf = Buffer::new(size_of::<SERVICE_STATUS_PROCESS>());
    let mut needed = 0;
    unsafe { QueryServiceStatusEx(h.0, SC_STATUS_PROCESS_INFO, Some(buf.bytes()), &mut needed) }
        .map_err(win)?;
    let mut next = Row::new(row.name.clone(), row.display.clone(), buf.head());
    next.start = row.start;
    next.delayed = row.delayed;
    next.description = row.description.clone();
    Ok(next)
}
pub(super) fn dependents(manager: &Handle, name: &str) -> Result<Vec<String>, Error> {
    let h = open(manager, name, SERVICE_ENUMERATE_DEPENDENTS)?;
    let (mut needed, mut count) = (0, 0);
    match unsafe {
        EnumDependentServicesW(h.0, SERVICE_STATE_ALL, None, 0, &mut needed, &mut count)
    } {
        Ok(()) => return Ok(vec![]),
        Err(e) if e.code().0 & 0xffff == 234 && needed <= 256 * 1024 => {}
        Err(e) => return Err(win(e)),
    }
    let mut buf = Buffer::new(needed as usize);
    unsafe {
        EnumDependentServicesW(
            h.0,
            SERVICE_STATE_ALL,
            Some(buf.0.as_mut_ptr().cast()),
            needed,
            &mut needed,
            &mut count,
        )
    }
    .map_err(win)?;
    Ok(buf
        .values::<ENUM_SERVICE_STATUSW>(buf.0.as_ptr().cast(), count as usize)
        .unwrap_or_default()
        .iter()
        .filter_map(|x| buf.text(x.lpServiceName))
        .collect())
}
#[derive(Clone, Serialize)]
pub(crate) struct Inventory {
    pub revision: String,
    pub rows: Vec<Row>,
    pub elapsed_ms: u64,
    pub partial: bool,
}
pub(super) fn collect(ticket: &Ticket) -> Result<Inventory, Error> {
    let start = Instant::now();
    let handle = manager(true)?;
    let mut rows = Vec::new();
    let mut partial = false;
    for kind in [ENUM_SERVICE_TYPE(SERVICE_WIN32.0 | 0x40), SERVICE_DRIVER] {
        let mut resume = 0;
        for page in 0..16 {
            check(ticket)?;
            let mut b = Buffer::new(256 * 1024);
            let (mut needed, mut count) = (0, 0);
            let res = unsafe {
                EnumServicesStatusExW(
                    handle.0,
                    SC_ENUM_PROCESS_INFO,
                    kind,
                    SERVICE_STATE_ALL,
                    Some(b.bytes()),
                    &mut needed,
                    &mut count,
                    Some(&mut resume),
                    PCWSTR::null(),
                )
            };
            let more = matches!(&res,Err(e) if e.code().0&0xffff==234);
            if !more {
                res.map_err(win)?;
            }
            let raw = b
                .values::<ENUM_SERVICE_STATUS_PROCESSW>(b.0.as_ptr().cast(), count as usize)
                .unwrap_or_default();
            for x in raw {
                check(ticket)?;
                if rows.len() >= 4096 {
                    partial = true;
                    break;
                }
                let Some(name) = b.text(x.lpServiceName) else {
                    partial = true;
                    continue;
                };
                let display = b.text(x.lpDisplayName).unwrap_or_else(|| name.clone());
                let mut row = Row::new(name, display, &x.ServiceStatusProcess);
                if let Err(e) = open(&handle, &row.name, SERVICE_QUERY_CONFIG)
                    .and_then(|h| annotate(&h, &mut row))
                {
                    row.config_error = Some(e.code);
                }
                if rows.len().is_multiple_of(24) {
                    ticket.progress("Чтение конфигураций SCM", None);
                }
                rows.push(row);
            }
            if !more || rows.len() >= 4096 {
                break;
            }
            if page == 15 {
                partial = true;
            }
        }
    }
    rows.sort_by(|a, b| a.name.cmp(&b.name));
    rows.dedup_by(|a, b| a.name.eq_ignore_ascii_case(&b.name));
    Ok(Inventory {
        revision: ticket.id().into(),
        rows,
        elapsed_ms: start.elapsed().as_millis() as u64,
        partial,
    })
}

#[test]
fn image_parser_keeps_only_an_unambiguous_path() {
    assert!(
        image(r#""C:\Program Files\Тест\app.exe" --argument secret"#)
            .unwrap()
            .ends_with("app.exe")
    );
    assert!(image(r"C:\Program Files\Тест\app.exe --unsafe").is_none());
    assert!(image(r"\\remote\share\app.exe").is_none());
    assert!(image(r"C:\app\..\app.exe").is_none());
}
