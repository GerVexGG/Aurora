use super::invalid;
use crate::aurora_core::{contracts::Error, operations::Ticket};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{collections::HashMap, path::PathBuf};

#[cfg(windows)]
#[path = "inventory/windows_sources.rs"]
pub(super) mod windows_sources;

pub(super) const LIMIT: usize = 4096;
type Sources = (HashMap<String, Record>, Vec<String>, usize);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Kind {
    Win32,
    Msi,
    Msix,
}
impl Kind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Win32 => "Win32",
            Self::Msi => "MSI",
            Self::Msix => "AppX / MSIX",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Entry {
    pub id: String,
    pub name: String,
    pub publisher: Option<String>,
    pub version: Option<String>,
    pub kind: Kind,
    pub architecture: Option<String>,
    pub date: Option<String>,
    pub installed_ms: Option<u64>,
    pub bytes: Option<u64>,
    pub location: Option<String>,
    pub scope: String,
    pub identifier: Option<String>,
    pub source: String,
    pub system: bool,
    pub component: Option<String>,
    pub management: String,
}

#[derive(Clone)]
pub(super) struct Record {
    pub entry: Entry,
    pub executable: Option<PathBuf>,
    pub logo: Option<PathBuf>,
    pub family: Option<String>,
    pub package_name: Option<String>,
}

#[derive(Clone, Serialize)]
pub(crate) struct Inventory {
    pub revision: String,
    pub observed_at: u64,
    pub entries: Vec<Entry>,
    pub warnings: Vec<String>,
    pub skipped: usize,
    pub elapsed_ms: u64,
}

impl Inventory {
    pub fn partial(&self) -> bool {
        self.skipped > 0 || !self.warnings.is_empty()
    }
}

pub(super) struct Collected {
    pub view: Inventory,
    pub records: HashMap<String, Record>,
}

pub(super) fn id(parts: &[&str]) -> String {
    let mut hash = Sha256::new();
    for part in parts {
        let normalized = part.to_lowercase();
        hash.update((normalized.len() as u64).to_le_bytes());
        hash.update(normalized.as_bytes());
    }
    format!("{:x}", hash.finalize())
}
pub(super) fn text(value: &str, limit: usize) -> Option<String> {
    let text: String = value
        .trim()
        .chars()
        .filter(|ch| !ch.is_control())
        .take(limit)
        .collect();
    (!text.trim().is_empty()).then_some(text)
}
pub(super) fn date(value: &str) -> Option<String> {
    if value.len() != 8 || !value.bytes().all(|ch| ch.is_ascii_digit()) {
        return None;
    }
    let year: u16 = value[..4].parse().ok()?;
    let month: u8 = value[4..6].parse().ok()?;
    let day: u8 = value[6..].parse().ok()?;
    let feb = if year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400)) {
        29
    } else {
        28
    };
    let days = match month {
        2 => feb,
        4 | 6 | 9 | 11 => 30,
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        _ => return None,
    };
    (year >= 1601 && day > 0 && day <= days).then(|| format!("{year:04}-{month:02}-{day:02}"))
}
pub(super) fn local_path(value: &str) -> Option<PathBuf> {
    use std::path::{Component, Path, Prefix};
    let value = value.trim().trim_matches('"');
    if value
        .split(['\\', '/'])
        .any(|segment| segment == "." || segment == "..")
        || value.len() > 4096
        || value.contains(['"', '<', '>', '|', '*', '?', '%'])
        || value.chars().any(char::is_control)
    {
        return None;
    }
    let mut parts = Path::new(value).components();
    if !matches!(parts.next(), Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::Disk(_)))
        || parts.next() != Some(Component::RootDir)
        || parts.clone().count() == 0
        || parts.any(|p| !matches!(p, Component::Normal(n) if !n.to_string_lossy().contains(':') && !n.to_string_lossy().ends_with(['.', ' '])))
    {
        return None;
    }
    Some(PathBuf::from(value))
}

pub(super) fn registered_exe(value: &str) -> Option<PathBuf> {
    let v = value.trim();
    let candidate = if let Some(quoted) = v.strip_prefix('"') {
        let (path, suffix) = quoted.split_once('"')?;
        if !suffix.trim().is_empty()
            && !suffix
                .trim()
                .strip_prefix(',')
                .is_some_and(|x| x.trim().parse::<i32>().is_ok())
        {
            return None;
        }
        path
    } else {
        match v.rsplit_once(',') {
            Some((path, index)) if index.trim().parse::<i32>().is_ok() => path,
            _ => v,
        }
    };
    let path = local_path(candidate)?;
    path.extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
        .then_some(path)
}

pub(super) fn same_registration(a: &Record, b: &Record) -> bool {
    let mut aa = a.entry.clone();
    let mut bb = b.entry.clone();
    aa.source.clear();
    bb.source.clear();
    aa == bb && a.executable == b.executable && a.logo == b.logo
}

pub(super) fn cancelled(ticket: &Ticket) -> Result<(), Error> {
    if ticket.cancelled() {
        Err(Error::cancelled("apps"))
    } else {
        Ok(())
    }
}

pub(super) fn collect(ticket: &Ticket) -> Result<Collected, Error> {
    let start = std::time::Instant::now();
    let (rows, warnings, skipped) = platform_collect(ticket)?;
    let mut entries: Vec<_> = rows.values().map(|row| row.entry.clone()).collect();
    entries.sort_unstable_by(|a, b| a.name.cmp(&b.name).then_with(|| a.id.cmp(&b.id)));
    let view = Inventory {
        revision: ticket.id().into(),
        observed_at: crate::aurora_core::contracts::now(),
        entries,
        warnings,
        skipped,
        elapsed_ms: start.elapsed().as_millis() as u64,
    };
    Ok(Collected {
        view,
        records: rows,
    })
}

#[cfg(windows)]
fn platform_collect(ticket: &Ticket) -> Result<Sources, Error> {
    windows_sources::collect(ticket)
}
#[cfg(not(windows))]
fn platform_collect(_: &Ticket) -> Result<Sources, Error> {
    Err(super::error(
        "apps_platform",
        crate::aurora_core::contracts::Category::Unsupported,
        "Инвентаризация приложений доступна в Windows.",
    ))
}

pub(super) fn validate_id(value: &str) -> Result<(), Error> {
    if value.len() != 64 || !value.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(invalid("Неверный идентификатор приложения."));
    }
    Ok(())
}

pub(super) fn under(path: &std::path::Path, root: &std::path::Path) -> bool {
    let (mut path, root) = (path.components(), root.components());
    for part in root {
        if !path.next().is_some_and(|p| {
            p.as_os_str().to_string_lossy().to_lowercase()
                == part.as_os_str().to_string_lossy().to_lowercase()
        }) {
            return false;
        }
    }
    path.next().is_some()
}

#[test]
fn paths_never_treat_sibling_or_device_as_app_files() {
    assert!(date("20240229").is_some());
    assert!(date("20230229").is_none());
    let first = id(&["hklm", "vendor", "1"]);
    assert_eq!(first, id(&["HKLM", "Vendor", "1"]));
    assert_ne!(first, id(&["hkcu", "vendor", "1"]));
    #[cfg(windows)]
    {
        assert!(local_path(r"C:\Программы\Тест").is_some());
        assert!(local_path(r"C:\foo\..\bar").is_none());
        assert!(local_path(r"\\server\apps\x.exe").is_none());
        assert!(local_path(r"C:\foo\bar.exe:stream").is_none());
        assert!(registered_exe(r#""C:\Program Files\A\foo.exe",0"#).is_some());
        assert!(registered_exe(r#""C:\Program Files\A\foo.exe" -x"#).is_none());
        assert!(!under(
            std::path::Path::new(r"C:\Applications\Demo Extra\tool.exe"),
            std::path::Path::new(r"C:\Applications\Demo")
        ));
    }
}
