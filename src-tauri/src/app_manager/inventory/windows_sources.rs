use super::{
    Entry, Kind, LIMIT, Record, Sources, cancelled, date, id, local_path, registered_exe,
    same_registration, text,
};
use crate::aurora_core::{contracts::Error, operations::Ticket};
use std::{
    collections::{BTreeSet, HashMap},
    io::ErrorKind,
    path::Path,
};
use windows::{
    ApplicationModel::{Package, PackageSignatureKind},
    Management::Deployment::{PackageManager, PackageTypes},
    System::ProcessorArchitecture,
    Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize},
    core::HSTRING,
};
use winreg::{RegKey, enums::*};

const UNINSTALL: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall";

fn reg_text(key: &RegKey, name: &str, limit: usize) -> Option<String> {
    let value = key.get_value::<String, _>(name).ok()?;
    text(&value, limit)
}

fn registered_uninstall(key: &RegKey) -> bool {
    use windows::{
        Win32::System::Registry::{HKEY, REG_EXPAND_SZ, REG_SZ, REG_VALUE_TYPE, RegQueryValueExW},
        core::w,
    };
    let mut kind = REG_VALUE_TYPE::default();
    let mut length = 0;
    // Null data requests the type and size without retrieving the registered command.
    let status = unsafe {
        RegQueryValueExW(
            HKEY(key.raw_handle() as _),
            w!("UninstallString"),
            None,
            Some(&mut kind),
            None,
            Some(&mut length),
        )
    };
    status.0 == 0 && matches!(kind, REG_SZ | REG_EXPAND_SZ) && length > 2
}

fn product_code(key: &str) -> Option<String> {
    let trimmed = key.strip_prefix('{')?.strip_suffix('}')?;
    let valid = trimmed.len() == 36
        && trimmed.bytes().enumerate().all(|(i, b)| {
            if [8, 13, 18, 23].contains(&i) {
                b == b'-'
            } else {
                b.is_ascii_hexdigit()
            }
        });
    valid.then(|| key.to_ascii_uppercase())
}

fn read_registration(key: &RegKey, subkey: &str, scope: &str, source: &str) -> Option<Record> {
    let name = reg_text(key, "DisplayName", 256)?;
    let flag = |name| key.get_value::<u32, _>(name).is_ok_and(|v| v != 0);
    let msi = flag("WindowsInstaller");
    let component = if reg_text(key, "ParentKeyName", 128).is_some()
        || reg_text(key, "ReleaseType", 128).is_some()
    {
        Some("Обновление или вспомогательный пакет".into())
    } else {
        None
    };
    let system = flag("SystemComponent") || component.is_some();
    // The value query only reads metadata. Neither uninstall command is retrieved or passed to IPC.
    let registered = msi || registered_uninstall(key);
    let registered_path = |name| {
        let raw: String = key.get_value(name).ok()?;
        (raw.len() <= 4096 && !raw.chars().any(char::is_control))
            .then(|| crate::expand_environment_path(&raw))
    };
    let executable = registered_path("DisplayIcon")
        .as_deref()
        .and_then(registered_exe);
    let location = registered_path("InstallLocation")
        .as_deref()
        .and_then(local_path)
        .map(|path| path.to_string_lossy().into_owned());
    Some(Record {
        entry: Entry {
            id: id(&["registry", scope, subkey]),
            name,
            version: reg_text(key, "DisplayVersion", 160),
            publisher: reg_text(key, "Publisher", 256),
            kind: if msi { Kind::Msi } else { Kind::Win32 },
            architecture: None, // WOW64 view does not establish architecture of the program.
            date: key
                .get_value::<String, _>("InstallDate")
                .ok()
                .as_deref()
                .and_then(date),
            installed_ms: None,
            bytes: key
                .get_value::<u32, _>("EstimatedSize")
                .ok()
                .map(|size| u64::from(size) * 1024),
            scope: scope.into(),
            location,
            source: source.into(),
            system,
            component,
            identifier: msi.then(|| product_code(subkey)).flatten(),
            management: if system || flag("NoRemove") {
                "restricted"
            } else if registered {
                "registered"
            } else {
                "unknown"
            }
            .into(),
        },
        executable,
        logo: None,
        family: None,
        package_name: None,
    })
}

pub(crate) struct Runtime;
impl Runtime {
    pub fn init() -> windows::core::Result<Self> {
        // A blocking worker owns the apartment for the duration of the enumeration.
        unsafe { RoInitialize(RO_INIT_MULTITHREADED) }?;
        Ok(Self)
    }
}
impl Drop for Runtime {
    fn drop(&mut self) {
        unsafe { RoUninitialize() };
    }
}

fn first_text(value: windows::core::Result<HSTRING>, limit: usize) -> Option<String> {
    text(&value.ok()?.to_string_lossy(), limit)
}

fn package_record(package: &Package, scope: &str) -> windows::core::Result<Option<Record>> {
    let identity = package.Id()?;
    let Some(full) = first_text(identity.FullName(), 256) else {
        return Ok(None);
    };
    let Some(short) = first_text(identity.Name(), 256) else {
        return Ok(None);
    };
    let name = first_text(package.DisplayName(), 256)
        .filter(|name| !name.starts_with("ms-resource:"))
        .unwrap_or(short);
    let version = identity
        .Version()
        .ok()
        .map(|v| format!("{}.{}.{}.{}", v.Major, v.Minor, v.Build, v.Revision));
    let architecture = identity.Architecture().ok().and_then(|arch| {
        Some(
            match arch {
                ProcessorArchitecture::X86 => "x86",
                ProcessorArchitecture::X64 => "x64",
                ProcessorArchitecture::Arm => "ARM",
                ProcessorArchitecture::Arm64 => "ARM64",
                ProcessorArchitecture::X86OnArm64 => "x86 on ARM64",
                ProcessorArchitecture::Neutral => "Neutral",
                _ => return None,
            }
            .to_owned(),
        )
    });
    let signature = package.SignatureKind().ok();
    let is_system = signature == Some(PackageSignatureKind::System);
    let component = if package.IsFramework().unwrap_or(false) {
        Some("Зависимость")
    } else if package.IsResourcePackage().unwrap_or(false) {
        Some("Ресурсный пакет")
    } else if package.IsBundle().unwrap_or(false) {
        Some("Пакет-комплект")
    } else if package.IsStub().unwrap_or(false) {
        Some("Пакет-заглушка")
    } else if is_system {
        Some("Системный пакет")
    } else {
        None
    };
    let installed_ms = package
        .InstalledDate()
        .ok()
        .and_then(|date| {
            (date.UniversalTime > 116_444_736_000_000_000).then_some(date.UniversalTime)
        })
        .map(|date| ((date - 116_444_736_000_000_000) / 10_000) as u64);
    let root = first_text(package.InstalledPath(), 4096)
        .as_deref()
        .and_then(local_path);
    let logo = root.as_deref().and_then(|root| {
        let uri = package.Logo().ok()?.RawUri().ok()?.to_string_lossy();
        let path = uri
            .strip_prefix("ms-appx:///")
            .map(|relative| root.join(relative.replace('/', "\\")))
            .or_else(|| local_path(&uri))?;
        let safe = local_path(path.to_str()?)?;
        super::under(&safe, root).then_some(safe)
    });
    let family = first_text(identity.FamilyName(), 256);
    Ok(Some(Record {
        entry: Entry {
            id: id(&[
                "msix",
                family.as_deref().unwrap_or(&full),
                architecture.as_deref().unwrap_or("?"),
                &identity.ResourceId().unwrap_or_default().to_string_lossy(),
                component.unwrap_or(""),
            ]),
            name,
            publisher: first_text(package.PublisherDisplayName(), 256)
                .or_else(|| first_text(identity.Publisher(), 256)),
            version,
            kind: Kind::Msix,
            architecture,
            date: None,
            installed_ms,
            bytes: None,
            location: root.map(|p| p.to_string_lossy().into_owned()),
            scope: scope.into(),
            identifier: Some(full.clone()),
            source: match signature {
                Some(PackageSignatureKind::Store) => "PackageManager · подпись Store",
                Some(PackageSignatureKind::System) => "PackageManager · системная подпись",
                _ => "PackageManager · AppX / MSIX",
            }
            .into(),
            system: is_system || component.is_some(),
            component: component.map(str::to_owned),
            management: if is_system || component.is_some() {
                "restricted"
            } else {
                "windows"
            }
            .into(),
        },
        executable: None,
        logo,
        family,
        package_name: Some(full),
    }))
}

fn packages(
    rows: &mut HashMap<String, Record>,
    ticket: &Ticket,
    warnings: &mut BTreeSet<String>,
    skipped: &mut usize,
) -> Result<(), Error> {
    let Ok(_apartment) = Runtime::init() else {
        warnings.insert("Не удалось инициализировать Windows Runtime для AppX / MSIX.".into());
        return Ok(());
    };
    let Ok(manager) = PackageManager::new() else {
        warnings.insert("Windows PackageManager недоступен.".into());
        return Ok(());
    };
    let types = PackageTypes::Main
        | PackageTypes::Framework
        | PackageTypes::Resource
        | PackageTypes::Bundle
        | PackageTypes::Optional
        | PackageTypes::Xap;
    let current = manager.FindPackagesByUserSecurityIdWithPackageTypes(&HSTRING::new(), types);
    let all = manager.FindPackagesWithPackageTypes(types);
    let mut full_names = BTreeSet::new();
    for (set, scope) in [
        (current, "Текущий пользователь"),
        (all, "Область регистрации не определена"),
    ] {
        let Ok(items) = set.and_then(|items| items.First()) else {
            warnings.insert(
                if scope == "Текущий пользователь" {
                    "Пакеты текущего пользователя недоступны."
                } else {
                    "Windows не дала доступ к пакетам всех профилей."
                }
                .into(),
            );
            continue;
        };
        loop {
            cancelled(ticket)?;
            if rows.len() >= LIMIT {
                warnings.insert("Достигнут предел записей. Инвентаризация частичная.".into());
                break;
            }
            match items.HasCurrent() {
                Ok(false) => break,
                Err(_) => {
                    *skipped += 1;
                    break;
                }
                Ok(true) => {}
            }
            match items.Current().and_then(|p| package_record(&p, scope)) {
                Ok(Some(mut row)) => {
                    if row
                        .package_name
                        .as_ref()
                        .is_some_and(|full| full_names.insert(full.to_lowercase()))
                    {
                        // A package family can have different versions simultaneously across profiles.
                        if rows.contains_key(&row.entry.id) {
                            row.entry.id = id(&[
                                "msix-side-by-side",
                                &row.entry.id,
                                row.package_name.as_deref().unwrap_or(""),
                            ]);
                        }
                        rows.insert(row.entry.id.clone(), row);
                    }
                }
                _ => *skipped += 1,
            }
            match items.MoveNext() {
                Ok(true) => {}
                Ok(false) => break,
                Err(_) => {
                    *skipped += 1;
                    break;
                }
            }
        }
    }
    Ok(())
}

pub(super) fn collect(ticket: &Ticket) -> Result<Sources, Error> {
    let mut rows = HashMap::new();
    let mut warnings = BTreeSet::new();
    let mut skipped = 0;
    for (root, scope, hive) in [
        (HKEY_LOCAL_MACHINE, "Все пользователи", "HKLM"),
        (HKEY_CURRENT_USER, "Текущий пользователь", "HKCU"),
    ] {
        for (flag, view) in [(KEY_WOW64_64KEY, "64"), (KEY_WOW64_32KEY, "32")] {
            cancelled(ticket)?;
            ticket.progress("Чтение реестра приложений", None);
            let reg = match RegKey::predef(root).open_subkey_with_flags(UNINSTALL, KEY_READ | flag)
            {
                Ok(reg) => reg,
                Err(error) if error.kind() == ErrorKind::NotFound => continue,
                Err(_) => {
                    warnings.insert(format!("{hive}, представление {view} недоступно."));
                    continue;
                }
            };
            for (index, key) in reg.enum_keys().enumerate() {
                cancelled(ticket)?;
                if index == LIMIT * 2 {
                    warnings.insert(format!(
                        "{hive}, представление {view}: достигнут предел перечисления."
                    ));
                    break;
                }
                if rows.len() >= LIMIT {
                    warnings.insert("Достигнут предел записей. Инвентаризация частичная.".into());
                    break;
                }
                let Ok(key) = key else {
                    skipped += 1;
                    continue;
                };
                let source = format!("{hive} · реестр {view}");
                let record = reg
                    .open_subkey_with_flags(&key, KEY_READ | flag)
                    .ok()
                    .and_then(|subkey| read_registration(&subkey, &key, scope, &source));
                if let Some(mut record) = record {
                    if let Some(prior) = rows.get_mut(&record.entry.id) {
                        if same_registration(prior, &record) {
                            prior.entry.source = format!("{hive} · реестр 64 / 32");
                            continue;
                        }
                        record.entry.id = id(&["registry-view", scope, &key, view]);
                    }
                    rows.insert(record.entry.id.clone(), record);
                } else {
                    skipped += 1;
                }
            }
        }
    }
    ticket.progress("Чтение AppX и MSIX", None);
    packages(&mut rows, ticket, &mut warnings, &mut skipped)?;
    Ok((rows, warnings.into_iter().collect(), skipped))
}

pub(in crate::app_manager) fn fixed_drive(path: &Path) -> bool {
    use std::os::windows::ffi::OsStrExt;
    use windows::{Win32::Storage::FileSystem::GetDriveTypeW, core::PCWSTR};
    let Some(prefix) = path.components().next() else {
        return false;
    };
    let root: Vec<u16> = prefix
        .as_os_str()
        .encode_wide()
        .chain([b'\\' as u16, 0])
        .collect();
    // DRIVE_FIXED. A mapped drive starts with a drive letter as well and must be excluded here.
    unsafe { GetDriveTypeW(PCWSTR(root.as_ptr())) == 3 }
}

pub(in crate::app_manager) fn package_process(
    pid: u32,
    identity: Option<crate::process_intelligence::Identity>,
) -> Option<String> {
    use crate::win_process_ffi::{ScopedHandle, filetime_ticks, query_handle_creation};
    use windows::{
        Win32::{
            Storage::Packaging::Appx::GetPackageFullName,
            System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION},
        },
        core::PWSTR,
    };
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.ok()?;
    let _handle = ScopedHandle(handle.0);
    if identity.is_some_and(|id| {
        !query_handle_creation(handle.0)
            .is_ok_and(|time| filetime_ticks(time) == id.creation_filetime)
    }) {
        return None;
    }
    let mut value = [0u16; 256];
    let mut length = value.len() as u32;
    let status =
        unsafe { GetPackageFullName(handle, &mut length, Some(PWSTR(value.as_mut_ptr()))) };
    (status.0 == 0 && length > 1 && length as usize <= value.len())
        .then(|| String::from_utf16_lossy(&value[..length as usize - 1]))
}

#[cfg(windows)]
pub(in crate::app_manager) fn manifest_exe(root: &Path) -> Option<std::path::PathBuf> {
    use std::os::windows::ffi::OsStrExt;
    use windows::{
        Win32::{
            Storage::Packaging::Appx::{AppxFactory, IAppxFactory},
            System::Com::{
                CLSCTX_INPROC_SERVER, CoCreateInstance, CoTaskMemFree, STGM_READ,
                STGM_SHARE_DENY_WRITE,
            },
            UI::Shell::SHCreateStreamOnFileEx,
        },
        core::{PCWSTR, w},
    };
    let _apartment = Runtime::init().ok()?;
    let manifest = root.join("AppxManifest.xml");
    let read = super::super::details::safe_file(&manifest).ok()?;
    if read.metadata().ok()?.len() > 2 * 1024 * 1024 {
        return None;
    }
    let wide: Vec<_> = manifest.as_os_str().encode_wide().chain([0]).collect();
    // Use the Windows manifest reader, never run or activate a package.
    unsafe {
        let stream = SHCreateStreamOnFileEx(
            PCWSTR(wide.as_ptr()),
            (STGM_READ | STGM_SHARE_DENY_WRITE).0,
            0,
            false,
            None,
        )
        .ok()?;
        let factory: IAppxFactory =
            CoCreateInstance(&AppxFactory, None, CLSCTX_INPROC_SERVER).ok()?;
        let apps = factory
            .CreateManifestReader(&stream)
            .ok()?
            .GetApplications()
            .ok()?;
        if !apps.GetHasCurrent().ok()?.as_bool() {
            return None;
        }
        let app = apps.GetCurrent().ok()?;
        if apps.MoveNext().ok()?.as_bool() {
            return None;
        }
        let value = app.GetStringValue(w!("Executable")).ok()?;
        let result = value.to_string();
        CoTaskMemFree(Some(value.0.cast()));
        let path = root.join(result.ok()?);
        let path = registered_exe(path.to_str()?)?;
        (super::under(&path, root) && super::super::details::safe_file(&path).is_ok())
            .then_some(path)
    }
}
