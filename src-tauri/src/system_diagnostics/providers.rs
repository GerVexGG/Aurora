use super::contracts::{Availability, Timing, safe_text};
use crate::aurora_core::{contracts::Error, operations::Ticket};
use serde::Deserialize;
use serde_json::Value;
use std::{
    collections::HashMap,
    process::Command,
    time::{Duration, Instant},
};

pub(super) const BASIC_SCRIPT: &str = include_str!("inventory.ps1");
pub(super) const SECURITY_SCRIPT: &str = include_str!("security.ps1");
pub(super) const DRIVERS_SCRIPT: &str = include_str!("drivers.ps1");
const COMMON: &str = include_str!("probe.ps1");
const MAX_OUTPUT: u64 = 1024 * 1024;

pub(super) struct Probe {
    pub bytes: Vec<u8>,
    pub status: Availability,
    pub duration_ms: u64,
}

#[cfg(windows)]
pub(super) fn run(
    command: &mut Command,
    ticket: &Ticket,
    timeout: Duration,
) -> Result<Probe, Error> {
    use std::{io::Read, os::windows::process::CommandExt, process::Stdio};
    let begin = Instant::now();
    let timeout = ticket.limit_timeout(timeout);
    let probe = |status, bytes| Probe {
        status,
        bytes,
        duration_ms: begin.elapsed().as_millis() as u64,
    };
    if ticket.cancelled() {
        return Err(Error::cancelled(super::SOURCE));
    }
    if timeout.is_zero() {
        return Ok(probe(Availability::Timeout, Vec::new()));
    }
    let mut child = match command
        .creation_flags(0x0800_0000)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
    {
        Ok(child) => child,
        Err(error) => {
            let status = match error.raw_os_error() {
                Some(5) => Availability::AccessDenied,
                Some(2 | 3) => Availability::Unsupported,
                Some(225 | 226 | 577 | 1260 | 1275) => Availability::DriverBlocked,
                _ => Availability::InitializationFailed,
            };
            return Ok(probe(status, Vec::new()));
        }
    };
    let Some(stdout) = child.stdout.take() else {
        let _ = child.kill();
        let _ = child.wait();
        return Ok(probe(Availability::InitializationFailed, Vec::new()));
    };
    let reader = std::thread::spawn(move || {
        let mut bytes = Vec::new();
        stdout
            .take(MAX_OUTPUT + 1)
            .read_to_end(&mut bytes)
            .map(|_| bytes)
    });
    let status = loop {
        let cancelled = ticket.cancelled();
        if cancelled || begin.elapsed() >= timeout {
            let _ = child.kill();
            let _ = child.wait();
            break Availability::Timeout;
        }
        match child.try_wait() {
            Ok(Some(s)) if s.success() => break Availability::Available,
            Ok(Some(_)) => break Availability::ServiceUnavailable,
            Ok(None) => std::thread::sleep(Duration::from_millis(25)),
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                break Availability::ServiceUnavailable;
            }
        }
    };
    let result = reader.join().ok().and_then(Result::ok);
    if ticket.cancelled() {
        return Err(Error::cancelled(super::SOURCE));
    }
    match result {
        Some(bytes) if bytes.len() as u64 <= MAX_OUTPUT => Ok(probe(status, bytes)),
        _ => Ok(probe(Availability::ServiceUnavailable, Vec::new())),
    }
}

#[cfg(not(windows))]
pub(super) fn run(_: &mut Command, _: &Ticket, _: Duration) -> Result<Probe, Error> {
    Ok(Probe {
        bytes: Vec::new(),
        status: Availability::Unsupported,
        duration_ms: 0,
    })
}

#[derive(Deserialize)]
struct Line {
    key: String,
    status: String,
    ms: u64,
    rows: Vec<Value>,
}

pub(super) struct Readings {
    sources: HashMap<String, Line>,
    fallback: Availability,
    pub duration_ms: u64,
}

impl Readings {
    pub fn rows(&self, query: &str) -> &[Value] {
        self.sources
            .get(query)
            .map_or(&[], |line| line.rows.as_slice())
    }

    pub fn first(&self, query: &str) -> &Value {
        self.rows(query).first().unwrap_or(&Value::Null)
    }

    pub fn status(&self, query: &str) -> Availability {
        match self.sources.get(query).map(|line| line.status.as_str()) {
            Some("no_rows" | "unknown") => Availability::Unknown,
            Some("ok") => Availability::Available,
            Some("access_denied") => Availability::AccessDenied,
            Some("timeout") => Availability::Timeout,
            Some("unsupported") => Availability::Unsupported,
            Some(_) => Availability::ServiceUnavailable,
            None if self.fallback == Availability::Available => Availability::ServiceUnavailable,
            None => self.fallback,
        }
    }

    pub fn timing(&self, query: &str, source: &'static str) -> Timing {
        Timing {
            source,
            status: self.status(query),
            duration_ms: self
                .sources
                .get(query)
                .map_or(self.duration_ms, |line| line.ms),
        }
    }

    pub fn from_probe(result: Probe) -> Self {
        let sources = result
            .bytes
            .split_inclusive(|&c| c == b'\n')
            .filter_map(|line| {
                if !line.ends_with(b"\n") {
                    return None;
                }
                let parsed: Line = serde_json::from_slice(line).ok()?;
                (parsed.key.len() <= 32 && parsed.rows.len() <= 2049)
                    .then(|| (parsed.key.clone(), parsed))
            })
            .take(24)
            .collect();
        Self {
            sources,
            fallback: result.status,
            duration_ms: result.duration_ms,
        }
    }
}

pub(super) fn powershell(
    script: &str,
    ticket: &Ticket,
    seconds: u64,
    device: Option<&str>,
) -> Result<Readings, Error> {
    let mut command = crate::windows_host::system_command("powershell");
    command
        .args(["-NoLogo", "-NoProfile", "-NonInteractive", "-Command"])
        .arg(format!("{COMMON}\n{script}"));
    if let Some(device) = device {
        command.env("AURORA_DIAG_DEVICE", device);
    }
    run(&mut command, ticket, Duration::from_secs(seconds)).map(Readings::from_probe)
}

pub(super) fn string(row: &Value, name: &str) -> Option<String> {
    safe_text(row.get(name)?.as_str()?)
}

pub(super) fn uint(row: &Value, name: &str) -> Option<u64> {
    let value = row.get(name)?;
    value.as_u64().or_else(|| value.as_str()?.parse().ok())
}

pub(super) fn flag(row: &Value, name: &str) -> Option<bool> {
    row.get(name)?.as_bool()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timeout_keeps_finished_sources_and_rejects_torn_lines() {
        let output = br#"{"key":"firmware","status":"ok","ms":9,"rows":[{"Name":"Fixture"}]}
{"key":"boot","status":"access_denied","ms":12,"rows":[]}
{"key":"unfinished","status":"ok""#;
        let report = Readings::from_probe(Probe {
            bytes: output.to_vec(),
            status: Availability::Timeout,
            duration_ms: 3000,
        });
        assert_eq!(
            string(report.first("firmware"), "Name").as_deref(),
            Some("Fixture")
        );
        assert_eq!(report.status("boot"), Availability::AccessDenied);
        assert_eq!(report.status("unfinished"), Availability::Timeout);
    }
}
