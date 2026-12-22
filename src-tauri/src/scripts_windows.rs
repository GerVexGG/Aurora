use super::{CREATE_NO_WINDOW, CapturedProcessResult};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use std::ffi::OsStr;
use std::io;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{HANDLE, WAIT_OBJECT_0};
use windows::Win32::Storage::FileSystem::{
    FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_ACCESS_INBOUND, ReadFile,
};
use windows::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, GetNamedPipeClientProcessId,
    PIPE_NOWAIT, PIPE_REJECT_REMOTE_CLIENTS,
};
use windows::Win32::System::Threading::{GetProcessId, WaitForSingleObject};
use windows::Win32::UI::Shell::{
    FOLDERID_ProgramFiles, SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW,
    ShellExecuteExW,
};
use windows::Win32::UI::WindowsAndMessaging::SW_HIDE;
use windows::core::{PCWSTR, w};

fn wide(text: &OsStr) -> Vec<u16> {
    text.encode_wide().chain(Some(0)).collect()
}

fn launch(
    exe: &Path,
    encoded: &str,
    working_directory: &Path,
    request_uac: bool,
) -> Result<OwnedHandle, String> {
    let flags = [
        "-NoProfile",
        "-NonInteractive",
        "-WindowStyle",
        "Hidden",
        "-EncodedCommand",
        encoded,
    ];
    if !request_uac {
        let child = Command::new(exe)
            .args(flags)
            .current_dir(working_directory)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .map_err(|err| format!("Не удалось запустить интерпретатор: {err}"))?;
        return Ok(child.into());
    }

    let file = wide(exe.as_os_str());
    let args = wide(OsStr::new(&flags.join(" ")));
    let directory = wide(working_directory.as_os_str());
    let mut command = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC,
        lpVerb: w!("runas"),
        lpFile: PCWSTR(file.as_ptr()),
        lpParameters: PCWSTR(args.as_ptr()),
        lpDirectory: PCWSTR(directory.as_ptr()),
        nShow: SW_HIDE.0,
        ..Default::default()
    };
    unsafe { ShellExecuteExW(&mut command) }
        .map_err(|err| format!("Не удалось запустить процесс через UAC: {err}"))?;
    if command.hProcess.is_invalid() {
        return Err("Windows не вернула процесс исполнения скрипта".into());
    }
    Ok(unsafe { OwnedHandle::from_raw_handle(command.hProcess.0) })
}

fn read_result(
    pipe: &OwnedHandle,
    process: &OwnedHandle,
    timeout: Duration,
    limit: usize,
) -> Result<Vec<u8>, String> {
    let process = HANDLE(process.as_raw_handle());
    let pid = unsafe { GetProcessId(process) };
    if pid == 0 {
        return Err("Не удалось идентифицировать исполнителя скрипта".into());
    }
    let pipe = HANDLE(pipe.as_raw_handle());
    let mut response = Vec::new();
    let mut buffer = [0u8; 16 * 1024];
    let deadline = Instant::now() + timeout + Duration::from_secs(12);
    let mut connected = false;
    loop {
        if !connected {
            let _ = unsafe { ConnectNamedPipe(pipe, None) };
            let mut client = 0;
            if unsafe { GetNamedPipeClientProcessId(pipe, &mut client) }.is_ok() && client != 0 {
                if client == pid {
                    connected = true;
                } else {
                    let _ = unsafe { DisconnectNamedPipe(pipe) };
                }
            }
        }
        if connected {
            let mut count = 0;
            match unsafe { ReadFile(pipe, Some(&mut buffer), Some(&mut count), None) } {
                Ok(()) if count > 0 => {
                    if response.len() + count as usize > limit {
                        return Err("Исполнитель превысил лимит вывода".into());
                    }
                    response.extend_from_slice(&buffer[..count as usize]);
                    continue;
                }
                Ok(()) => {}
                Err(_) if io::Error::last_os_error().raw_os_error() == Some(109) => break,
                Err(error) if io::Error::last_os_error().raw_os_error() != Some(232) => {
                    return Err(format!("Не удалось прочитать результат скрипта: {error}"));
                }
                Err(_) => {}
            }
        }
        if unsafe { WaitForSingleObject(process, 0) } == WAIT_OBJECT_0 {
            break;
        }
        if Instant::now() >= deadline {
            return Err("Истёк таймаут ожидания исполнителя скрипта".into());
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    Ok(response)
}

fn parse_response(bytes: &[u8], limit: usize) -> Result<CapturedProcessResult, String> {
    let malformed = || "Исполнитель скрипта не вернул корректный результат".to_string();
    let text = std::str::from_utf8(bytes).map_err(|_| malformed())?;
    let parts: Vec<_> = text.lines().collect();
    let [
        status,
        timed_out,
        stdout_truncated,
        stderr_truncated,
        stdout,
        stderr,
    ] = parts.as_slice()
    else {
        return Err(malformed());
    };
    let parse_bool = |value: &str| match value {
        "True" => Ok(true),
        "False" => Ok(false),
        _ => Err(malformed()),
    };
    let timed_out = parse_bool(timed_out)?;
    let code = status.parse::<i32>().map_err(|_| malformed())?;
    let stdout = STANDARD.decode(stdout).map_err(|_| malformed())?;
    let stderr = STANDARD.decode(stderr).map_err(|_| malformed())?;
    if stdout.len() > limit || stderr.len() > limit {
        return Err(malformed());
    }
    Ok(CapturedProcessResult {
        exit_code: (!timed_out).then_some(code),
        timed_out,
        stdout,
        stderr,
        stdout_truncated: parse_bool(stdout_truncated)?,
        stderr_truncated: parse_bool(stderr_truncated)?,
    })
}

pub(super) fn run(
    path: &Path,
    hash: &str,
    length: usize,
    kind: &str,
    timeout: Duration,
    limit: usize,
    request_uac: bool,
) -> Result<CapturedProcessResult, String> {
    let stage = crate::windows_host::known_folder(&FOLDERID_ProgramFiles)
        .ok_or("Не удалось определить защищённый системный каталог")?;
    run_with_stage(
        path,
        hash,
        length,
        kind,
        timeout,
        limit,
        request_uac,
        &stage,
        "S-1-5-32-544",
    )
}

#[allow(clippy::too_many_arguments)]
fn run_with_stage(
    path: &Path,
    hash: &str,
    length: usize,
    kind: &str,
    timeout: Duration,
    limit: usize,
    request_uac: bool,
    stage: &Path,
    owner_sid: &str,
) -> Result<CapturedProcessResult, String> {
    let executable = |name| {
        crate::windows_host::system_path(name)
            .ok_or_else(|| format!("Системная утилита {name} недоступна"))
    };
    let powershell = executable("powershell")?;
    let (interp, extension) = match kind {
        "cmd" => (executable("cmd")?, "cmd"),
        "vbs" => (executable("cscript")?, "vbs"),
        "powershell" => (powershell.clone(), "ps1"),
        _ => return Err("Неподдерживаемый тип скрипта".into()),
    };
    let pipe_name = format!(
        "aurora-script-{}",
        crate::drop_server::generate_secure_token()?
    );
    let pipe_path = wide(OsStr::new(&format!(r"\\.\pipe\{pipe_name}")));
    let raw = unsafe {
        CreateNamedPipeW(
            PCWSTR(pipe_path.as_ptr()),
            PIPE_ACCESS_INBOUND | FILE_FLAG_FIRST_PIPE_INSTANCE,
            PIPE_NOWAIT | PIPE_REJECT_REMOTE_CLIENTS,
            1,
            0,
            32 * 1024,
            0,
            None,
        )
    };
    if raw.is_invalid() {
        return Err(format!(
            "Не удалось создать канал вывода: {}",
            io::Error::last_os_error()
        ));
    }
    let pipe = unsafe { OwnedHandle::from_raw_handle(raw.0) };
    let mut body = String::new();
    for (key, value) in [
        ("inputPath", path.to_string_lossy().as_ref()),
        ("expectedHash", hash),
        ("trustedParent", stage.to_string_lossy().as_ref()),
        ("ownerSid", owner_sid),
        ("interpreter", interp.to_string_lossy().as_ref()),
        (
            "taskkill",
            executable("taskkill")?.to_string_lossy().as_ref(),
        ),
        ("extension", extension),
        ("resultPipe", &pipe_name),
    ] {
        body.push_str(&format!("${key} = '{}'\n", value.replace('\'', "''")));
    }
    body.push_str(&format!(
        "$expectedLength = {length}\n$timeoutMs = {}\n$captureLimit = {limit}\n",
        timeout.as_millis(),
    ));
    body.push_str(include_str!("scripts_elevated.ps1"));
    let encoded = STANDARD.encode(
        body.encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect::<Vec<_>>(),
    );
    let working_directory = powershell
        .parent()
        .ok_or("Каталог Windows PowerShell недоступен")?;
    let process = launch(&powershell, &encoded, working_directory, request_uac)?;
    let response = read_result(&pipe, &process, timeout, 4 * limit + 1024)?;
    parse_response(&response, limit)
}

#[test]
fn encoded_runner_reports_real_exit_code_and_bounded_output() {
    use sha2::{Digest, Sha256};
    let fixture = tempfile::tempdir().unwrap();
    let script = fixture.path().join("input.ps1");
    let body = b"[Console]::Out.Write('o' * 75000); [Console]::Error.Write('finished'); exit 17";
    std::fs::write(&script, body).unwrap();
    let sid = crate::windows_host::system_command("powershell")
        .args([
            "-NoProfile",
            "-Command",
            "[Security.Principal.WindowsIdentity]::GetCurrent().User.Value",
        ])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .unwrap();
    assert!(sid.status.success());
    let sid = std::str::from_utf8(&sid.stdout).unwrap().trim();
    let hash = format!("{:X}", Sha256::digest(body));
    let result = run_with_stage(
        &script,
        &hash,
        body.len(),
        "powershell",
        Duration::from_secs(12),
        4096,
        false,
        fixture.path(),
        sid,
    )
    .unwrap();
    assert_eq!(
        result.exit_code,
        Some(17),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert_eq!(result.stdout.len(), 4096);
    assert!(result.stdout_truncated);
    assert_eq!(result.stderr, b"finished");
    assert_eq!(std::fs::read_dir(fixture.path()).unwrap().count(), 1);
}
