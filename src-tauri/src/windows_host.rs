use std::process::Command;

#[cfg(windows)]
fn directory(windows_root: bool) -> Option<std::path::PathBuf> {
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt;
    use windows::Win32::System::SystemInformation::{
        GetSystemDirectoryW, GetSystemWindowsDirectoryW,
    };

    let mut buffer = vec![0; 32768];
    let length = unsafe {
        if windows_root {
            GetSystemWindowsDirectoryW(Some(&mut buffer))
        } else {
            GetSystemDirectoryW(Some(&mut buffer))
        }
    } as usize;
    if length == 0 || length >= buffer.len() {
        return None;
    }
    Some(OsString::from_wide(&buffer[..length]).into())
}

#[cfg(windows)]
pub(crate) fn windows_directory() -> Option<std::path::PathBuf> {
    directory(true)
}

#[cfg(windows)]
pub(crate) fn known_folder(id: &windows::core::GUID) -> Option<std::path::PathBuf> {
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt;
    use windows::Win32::System::Com::CoTaskMemFree;
    use windows::Win32::UI::Shell::{KF_FLAG_DEFAULT, SHGetKnownFolderPath};

    unsafe {
        let value = SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None).ok()?;
        let path = OsString::from_wide(value.as_wide());
        CoTaskMemFree(Some(value.as_ptr().cast()));
        Some(path.into())
    }
}

#[cfg(windows)]
pub(crate) fn system_path(name: &str) -> Option<std::path::PathBuf> {
    let (at_root, relative) = match name.trim_end_matches(".exe") {
        "powershell" => (false, "WindowsPowerShell/v1.0/powershell.exe"),
        "mmc" => (false, "mmc.exe"),
        "devmgmt.msc" => (false, "devmgmt.msc"),
        "nvidia-smi" => (false, "nvidia-smi.exe"),
        "explorer" => (true, "explorer.exe"),
        "cmd" => (false, "cmd.exe"),
        "cscript" => (false, "cscript.exe"),
        "ipconfig" => (false, "ipconfig.exe"),
        "nslookup" => (false, "nslookup.exe"),
        "ping" => (false, "ping.exe"),
        "rundll32" => (false, "rundll32.exe"),
        "schtasks" => (false, "schtasks.exe"),
        "shutdown" => (false, "shutdown.exe"),
        "taskkill" => (false, "taskkill.exe"),
        _ => return None,
    };
    directory(at_root).map(|base| base.join(relative))
}

pub(crate) fn system_command(name: &str) -> Command {
    #[cfg(windows)]
    {
        // An empty image path fails to spawn. Never fall back to PATH on Windows.
        Command::new(system_path(name).unwrap_or_default())
    }
    #[cfg(not(windows))]
    {
        Command::new(name)
    }
}

#[cfg(windows)]
pub(crate) fn process_token_elevation() -> windows::core::Result<bool> {
    use windows::Win32::Foundation::{CloseHandle, HANDLE};
    use windows::Win32::Security::{
        GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation,
    };
    use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    unsafe {
        let mut token = HANDLE::default();
        OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token)?;
        let mut elevation = TOKEN_ELEVATION::default();
        let mut length = 0;
        let result = GetTokenInformation(
            token,
            TokenElevation,
            Some((&mut elevation as *mut TOKEN_ELEVATION).cast()),
            size_of::<TOKEN_ELEVATION>() as u32,
            &mut length,
        );
        let _ = CloseHandle(token);
        result.map(|()| elevation.TokenIsElevated != 0)
    }
}

#[cfg(windows)]
pub(crate) fn token_is_elevated() -> bool {
    process_token_elevation().unwrap_or(false)
}

#[test]
#[cfg(windows)]
fn known_windows_tools_resolve_directly_to_absolute_paths() {
    for tool in ["powershell", "cmd.exe", "schtasks", "explorer", "shutdown"] {
        let path = system_path(tool).expect("known system image");
        assert!(path.is_absolute() && path.is_file(), "{path:?}");
    }
    assert!(system_path("../tool.exe").is_none());
}
