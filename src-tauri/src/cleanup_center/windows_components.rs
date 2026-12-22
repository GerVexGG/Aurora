use super::cancelled;
use crate::{
    app_manager::{AppComponent, AppComponentDetails},
    aurora_core::{contracts::Error, operations::Ticket},
};
use serde::{Deserialize, Serialize};
use std::{
    io::Read,
    process::Stdio,
    time::{Duration, Instant},
};
use windows::{ApplicationModel::Package, Management::Deployment::PackageManager, core::HSTRING};

#[derive(Clone, Serialize)]
pub(crate) struct Feature {
    pub id: String,
    pub name: String,
    pub state: &'static str,
}
#[derive(Deserialize)]
struct NativeFeature {
    #[serde(rename = "Name")]
    name: Option<String>,
    #[serde(rename = "Caption")]
    caption: Option<String>,
    #[serde(rename = "InstallState")]
    state: Option<u32>,
}
pub(super) struct FeatureResult {
    pub items: Vec<Feature>,
    pub partial: bool,
}

pub(super) fn features(ticket: &Ticket) -> Result<Option<FeatureResult>, Error> {
    // Read-only CIM source. No user-provided fields are interpolated into this command.
    const QUERY: &str = "[Console]::OutputEncoding=[Text.Encoding]::UTF8; $ErrorActionPreference='Stop'; $r=@(Get-CimInstance -ClassName Win32_OptionalFeature | Select-Object -First 513 Name,Caption,InstallState); ConvertTo-Json -Depth 2 -Compress -InputObject $r";
    use std::os::windows::process::CommandExt;
    let mut child = match crate::windows_host::system_command("powershell")
        .creation_flags(0x08000000)
        .args(["-NoProfile", "-NonInteractive", "-Command", QUERY])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()
    {
        Ok(child) => child,
        Err(_) => return Ok(None),
    };
    let Some(stdout) = child.stdout.take() else {
        let _ = child.kill();
        let _ = child.wait();
        return Ok(None);
    };
    let reader = std::thread::spawn(move || {
        let mut bytes = Vec::new();
        stdout.take(512 * 1024 + 1).read_to_end(&mut bytes).ok()?;
        (bytes.len() <= 512 * 1024).then_some(bytes)
    });
    let end = Instant::now() + Duration::from_secs(6);
    let status = loop {
        if ticket.cancelled() || Instant::now() >= end {
            let _ = child.kill();
            let _ = child.wait();
            break None;
        }
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) => std::thread::sleep(Duration::from_millis(30)),
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
        }
    };
    let output = reader.join().ok().flatten();
    cancelled(ticket)?;
    if !status.is_some_and(|s| s.success()) {
        return Ok(None);
    }
    Ok(output
        .as_deref()
        .and_then(|bytes| serde_json::from_slice::<Vec<NativeFeature>>(bytes).ok())
        .map(normalize_features))
}

fn normalize_features(features: Vec<NativeFeature>) -> FeatureResult {
    let mut result = FeatureResult {
        items: Vec::new(),
        partial: features.len() > 512,
    };
    let mut seen = std::collections::HashSet::new();
    for feature in features.into_iter().take(512) {
        let Some(id) = feature.name.filter(|id| {
            !id.trim().is_empty() && id.chars().count() <= 260 && !id.chars().any(char::is_control)
        }) else {
            result.partial = true;
            continue;
        };
        if !seen.insert(id.to_lowercase()) {
            result.partial = true;
            continue;
        }
        let name = feature
            .caption
            .filter(|s| {
                !s.trim().is_empty() && s.chars().count() <= 512 && !s.chars().any(char::is_control)
            })
            .unwrap_or_else(|| id.clone());
        let state = match feature.state {
            Some(1) => "enabled",
            Some(2) => "disabled",
            Some(3) => "absent",
            _ => {
                result.partial = true;
                "unknown"
            }
        };
        result.items.push(Feature { id, name, state });
    }
    result
}

#[test]
fn optional_features_keep_unicode_and_propagate_dropped_rows() {
    let id = "ф".repeat(260);
    let result = normalize_features(vec![
        NativeFeature {
            name: Some(id.clone()),
            caption: None,
            state: Some(1),
        },
        NativeFeature {
            name: Some(String::new()),
            caption: None,
            state: Some(2),
        },
        NativeFeature {
            name: Some("one".into()),
            caption: None,
            state: None,
        },
    ]);
    assert_eq!(result.items[0].id, id);
    assert_eq!(result.items[1].state, "unknown");
    assert_eq!(result.items.len(), 2);
    assert!(result.partial);
}
pub(super) fn provisioned(
    ticket: &Ticket,
) -> Result<Option<std::collections::HashSet<String>>, Error> {
    let Ok(_apartment) = crate::app_manager::PackageRuntime::init() else {
        return Ok(None);
    };
    let Ok(data) = PackageManager::new().and_then(|manager| manager.FindProvisionedPackages())
    else {
        return Ok(None);
    };
    let Ok(size) = data.Size() else {
        return Ok(None);
    };
    if size > 4096 {
        return Ok(None);
    }
    let mut names = std::collections::HashSet::new();
    for i in 0..size {
        cancelled(ticket)?;
        let Ok(name) = data
            .GetAt(i)
            .and_then(|p| p.Id())
            .and_then(|id| id.FamilyName())
        else {
            return Ok(None);
        };
        names.insert(name.to_string_lossy().to_lowercase());
    }
    Ok(Some(names))
}
pub(super) fn describe(application: &AppComponent) -> Option<AppComponentDetails> {
    let full = application.package_name.as_deref()?;
    let _apartment = crate::app_manager::PackageRuntime::init().ok()?;
    let pkg = PackageManager::new()
        .ok()?
        .FindPackageByPackageFullName(&HSTRING::from(full))
        .ok()?;
    fn name(package: Package) -> Option<String> {
        package
            .Id()
            .ok()?
            .FullName()
            .ok()
            .map(|s| s.to_string_lossy())
    }
    let description = pkg
        .Description()
        .ok()
        .map(|s| s.to_string_lossy())
        .filter(|s| !s.trim().is_empty() && !s.starts_with("ms-resource:"))
        .map(|s| s.chars().take(1200).collect());
    let dependencies = pkg.Dependencies().ok().and_then(|deps| {
        let count = deps.Size().ok()?;
        (count <= 128).then(|| {
            (0..count)
                .filter_map(|i| deps.GetAt(i).ok().and_then(name))
                .collect()
        })
    });
    Some(AppComponentDetails {
        description,
        dependencies,
    })
}
