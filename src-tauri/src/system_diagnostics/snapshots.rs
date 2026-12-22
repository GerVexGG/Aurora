use super::{
    check_registry::{Check, Mode},
    engine::{Execution, SCHEMA, Scan},
    rules::Status,
};
use crate::aurora_core::{
    self,
    contracts::{Category, Error, now},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeSet,
    fs::{self, File},
    io::Read,
    path::Path,
    sync::Mutex,
};

const ROOT: &str = "diagnostic-snapshots.json";
const MAX: usize = 24;
const LIMIT: u64 = 8 * 1024 * 1024;
const DAY: u64 = 86_400_000;
const SOURCE: &str = "diagnostics";

#[derive(Deserialize, Serialize)]
struct Document {
    schema: u32,
    days: u16,
    preset: Vec<Check>,
    scans: Vec<Scan>,
}
impl Default for Document {
    fn default() -> Self {
        Self {
            schema: SCHEMA,
            days: 30,
            preset: vec![],
            scans: vec![],
        }
    }
}

#[derive(Default)]
pub(super) struct Store(Mutex<()>);

#[derive(Serialize)]
pub(crate) struct Summary {
    id: String,
    mode: Mode,
    at: u64,
    elapsed_ms: u64,
    total: usize,
    attempted: usize,
    incomplete: usize,
    critical: usize,
    warning: usize,
    cancelled: bool,
    differences: Option<usize>,
}

impl From<&Scan> for Summary {
    fn from(scan: &Scan) -> Self {
        let findings = scan.checks.iter().flat_map(|check| &check.data.findings);
        Self {
            id: scan.id.clone(),
            mode: scan.mode,
            at: scan.started_at,
            elapsed_ms: scan.elapsed_ms,
            total: scan.checks.len(),
            attempted: scan.attempted(),
            incomplete: scan.incomplete(),
            cancelled: scan.cancelled,
            critical: findings
                .clone()
                .filter(|r| r.status == Status::Critical)
                .count(),
            warning: findings.filter(|r| r.status == Status::Warning).count(),
            differences: None,
        }
    }
}

#[derive(Serialize)]
pub(crate) struct Listing {
    days: u16,
    limit: usize,
    items: Vec<Summary>,
}

fn error(code: &str, category: Category, message: &str) -> Error {
    Error::new(code, category, SOURCE, message)
}

fn load(path: &Path) -> Result<Document, Error> {
    let file = match File::open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Document::default()),
        Err(e) => return Err(Error::io(SOURCE, &e)),
    };
    let mut bytes = Vec::new();
    file.take(LIMIT + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| Error::io(SOURCE, &e))?;
    let corrupt = || {
        error(
            "diagnostic_snapshot_format",
            Category::Unsupported,
            "Файл снимков повреждён, превышает предел или создан несовместимой версией. Исходный файл сохранён.",
        )
    };
    if bytes.len() as u64 > LIMIT {
        return Err(corrupt());
    }
    let document: Document = serde_json::from_slice(&bytes).map_err(|_| corrupt())?;
    if document.schema != SCHEMA
        || document.scans.len() > MAX
        || !(1..=180).contains(&document.days)
        || document
            .scans
            .iter()
            .any(|s| s.schema != SCHEMA || !valid_scan(s))
    {
        return Err(corrupt());
    }
    Ok(document)
}

fn valid_scan(scan: &Scan) -> bool {
    aurora_core::operations::validate_id(&scan.id).is_ok()
        && scan.checks.len() <= super::check_registry::REGISTRY.len()
        && scan.checks.iter().all(|r| {
            r.data.findings.len() <= 64
                && r.data.events.as_ref().is_none_or(|e| e.groups.len() <= 640)
        })
}

fn prune(document: &mut Document) {
    let since = now().saturating_sub(u64::from(document.days) * DAY);
    document.scans.retain(|s| s.started_at >= since);
    document
        .scans
        .sort_by_key(|s| std::cmp::Reverse(s.started_at));
    document.scans.truncate(MAX);
}

fn lookup<'a>(doc: &'a Document, id: &str) -> Result<&'a Scan, Error> {
    doc.scans.iter().find(|s| s.id == id).ok_or_else(|| {
        error(
            "diagnostic_snapshot_missing",
            Category::NotFound,
            "Снимок отсутствует или срок его хранения истёк.",
        )
    })
}

impl Store {
    fn with<T>(
        &self,
        write: bool,
        action: impl FnOnce(&mut Document) -> Result<T, Error>,
    ) -> Result<T, Error> {
        let path = crate::profile::file(ROOT).map_err(|_| {
            error(
                "diagnostic_store_path",
                Category::DependencyUnavailable,
                "Профиль AURORA недоступен.",
            )
        })?;
        self.with_path(&path, write, action)
    }

    fn with_path<T>(
        &self,
        path: &Path,
        write: bool,
        action: impl FnOnce(&mut Document) -> Result<T, Error>,
    ) -> Result<T, Error> {
        let _guard = self.0.lock().map_err(|_| {
            error(
                "diagnostic_store_busy",
                Category::ResourceBusy,
                "Хранилище снимков недоступно.",
            )
        })?;
        let lock = if write {
            let parent = path.parent().unwrap_or_else(|| Path::new("."));
            fs::create_dir_all(parent).map_err(|e| Error::io(SOURCE, &e))?;
            let file = fs::OpenOptions::new()
                .read(true)
                .write(true)
                .create(true)
                .truncate(false)
                .open(path.with_extension("lock"))
                .map_err(|e| Error::io(SOURCE, &e))?;
            file.try_lock().map_err(|_| {
                error(
                    "diagnostic_store_busy",
                    Category::ResourceBusy,
                    "Другой экземпляр сохраняет диагностику.",
                )
            })?;
            Some(file)
        } else {
            None
        };
        let mut doc = load(path)?;
        prune(&mut doc);
        let answer = action(&mut doc)?;
        if write {
            let data = serde_json::to_vec(&doc).map_err(|_| {
                error(
                    "diagnostic_store_data",
                    Category::InternalError,
                    "Не удалось сериализовать снимки.",
                )
            })?;
            if data.len() as u64 > LIMIT {
                return Err(error(
                    "diagnostic_store_size",
                    Category::ResourceBusy,
                    "Хранилище достигло предела объёма.",
                ));
            }
            aurora_core::atomic_file(path, &data, true).map_err(|e| Error::io(SOURCE, &e))?;
        }
        drop(lock);
        Ok(answer)
    }

    pub fn list(&self) -> Result<Listing, Error> {
        self.with(false, |doc| {
            let items = doc
                .scans
                .iter()
                .enumerate()
                .map(|(idx, scan)| {
                    let mut summary = Summary::from(scan);
                    summary.differences = doc.scans[idx + 1..]
                        .iter()
                        .find(|before| {
                            before.rules_version == scan.rules_version
                                && !before.cancelled
                                && !scan.cancelled
                                && before
                                    .checks
                                    .iter()
                                    .map(|r| r.id)
                                    .eq(scan.checks.iter().map(|r| r.id))
                        })
                        .map(|before| {
                            diff(before, scan)
                                .iter()
                                .filter(|r| r.kind != "coverage")
                                .count()
                        });
                    summary
                })
                .collect();
            Ok(Listing {
                days: doc.days,
                limit: MAX,
                items,
            })
        })
    }

    pub fn get(&self, id: &str) -> Result<Scan, Error> {
        self.with(false, |d| Ok(lookup(d, id)?.clone()))
    }
    pub fn compare(&self, before: &str, after: &str) -> Result<Vec<Change>, Error> {
        self.with(false, |d| Ok(diff(lookup(d, before)?, lookup(d, after)?)))
    }
    pub fn save(&self, scan: Scan) -> Result<Summary, Error> {
        if !valid_scan(&scan) {
            return Err(Error::invalid(SOURCE, "Недопустимый снимок диагностики."));
        }
        self.with(true, |d| {
            let summary = Summary::from(&scan);
            d.scans.retain(|s| s.id != scan.id);
            d.scans.push(scan);
            prune(d);
            Ok(summary)
        })
    }
    pub fn remove(&self, id: &str) -> Result<(), Error> {
        self.with(true, |d| {
            lookup(d, id)?;
            d.scans.retain(|s| s.id != id);
            Ok(())
        })
    }
    pub fn retention(&self, days: u16) -> Result<(), Error> {
        if !(1..=180).contains(&days) {
            return Err(Error::invalid(SOURCE, "Укажите срок от 1 до 180 дней."));
        }
        self.with(true, |d| {
            d.days = days;
            prune(d);
            Ok(())
        })
    }
    pub fn preset(&self, selected: Option<Vec<Check>>) -> Result<Vec<Check>, Error> {
        self.with(selected.is_some(), |d| {
            if let Some(selection) = selected {
                let wanted: BTreeSet<_> = selection.into_iter().collect();
                d.preset = wanted.into_iter().collect();
            }
            Ok(d.preset.clone())
        })
    }
}

#[derive(Debug, Serialize)]
pub(crate) struct Change {
    check: Check,
    kind: &'static str,
    title: String,
    before: Option<String>,
    after: Option<String>,
}

fn diff(before: &Scan, after: &Scan) -> Vec<Change> {
    let checks: BTreeSet<_> = before
        .checks
        .iter()
        .chain(&after.checks)
        .map(|r| r.id)
        .collect();
    let mut out = Vec::new();
    for check in checks {
        let orow = before.checks.iter().find(|r| r.id == check);
        let nrow = after.checks.iter().find(|r| r.id == check);
        let mut add = |kind, title, previous, next| {
            out.push(Change {
                check,
                kind,
                title,
                before: previous,
                after: next,
            })
        };
        let (Some(old), Some(new)) = (orow, nrow) else {
            add(
                "coverage",
                check.descriptor().title.into(),
                orow.map(|r| format!("{:?}", r.data.execution)),
                nrow.map(|r| format!("{:?}", r.data.execution)),
            );
            continue;
        };
        if before.schema != after.schema
            || old.rule != new.rule
            || before.rules_version != after.rules_version
        {
            add(
                "rules",
                check.descriptor().title.into(),
                Some(old.rule.to_string()),
                Some(new.rule.to_string()),
            );
            continue;
        }
        let comparable = old.data.execution == Execution::Completed
            && new.data.execution == Execution::Completed;
        if !comparable {
            add(
                "coverage",
                check.descriptor().title.into(),
                Some(format!("{:?}", old.data.execution)),
                Some(format!("{:?}", new.data.execution)),
            );
            continue;
        }
        for current in new.data.findings.iter().filter(|r| r.status.observed()) {
            let prior = old.data.findings.iter().find(|r| {
                r.key == current.key && r.title == current.title && r.source == current.source
            });
            match prior {
                Some(prior)
                    if prior.status.observed()
                        && (prior.status != current.status
                            || (comparable
                                && matches!(
                                    check,
                                    Check::Hardware | Check::Firmware | Check::Cpu | Check::Memory
                                )
                                && prior.evidence != current.evidence)) =>
                {
                    add(
                        "changed",
                        current.title.clone(),
                        Some(prior.evidence.clone()),
                        Some(current.evidence.clone()),
                    )
                }
                None if comparable => add(
                    "new",
                    current.title.clone(),
                    None,
                    Some(current.evidence.clone()),
                ),
                _ => {}
            }
        }
        if comparable
            && matches!(
                check,
                Check::Network | Check::Services | Check::Drivers | Check::Smart
            )
        {
            for previous in old
                .data
                .findings
                .iter()
                .filter(|r| matches!(r.status, Status::Critical | Status::Warning))
            {
                if new.data.findings.iter().all(|r| r.key != previous.key)
                    && new.data.findings.iter().all(|r| r.status.observed())
                {
                    add(
                        "not_observed",
                        previous.title.clone(),
                        Some(previous.evidence.clone()),
                        None,
                    );
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::system_diagnostics::{
        engine::{ResultData, ResultRow},
        rules,
    };
    fn scan(checks: Vec<ResultRow>) -> Scan {
        Scan {
            schema: SCHEMA,
            id: "0011223344556677".into(),
            app_version: "fixture".into(),
            rules_version: 1,
            mode: Mode::Custom,
            started_at: now(),
            elapsed_ms: 0,
            cancelled: false,
            checks,
        }
    }
    #[test]
    fn missing_check_is_only_a_coverage_change() {
        let f = rules::finding(
            Check::Smart,
            "disk",
            Status::Warning,
            "warning",
            "fixture",
            now(),
            ("", "", ""),
        );
        let a = scan(vec![ResultRow {
            id: Check::Smart,
            rule: 1,
            elapsed_ms: 1,
            route: "storage".into(),
            data: ResultData::new(vec![f], false),
        }]);
        let started = std::time::Instant::now();
        let changes = diff(&a, &scan(vec![]));
        eprintln!("fixture_compare_us={}", started.elapsed().as_micros());
        assert_eq!(changes.len(), 1);
        assert_eq!(changes[0].kind, "coverage");
    }
    #[test]
    fn local_snapshot_round_trips_prunes_and_preserves_damaged_file() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("store.json");
        let store = Store::default();
        let fixture = scan(Vec::new());
        store
            .with_path(&file, true, |doc| {
                doc.preset = vec![Check::Events];
                doc.scans.push(fixture.clone());
                let mut expired = fixture.clone();
                expired.id = "0000000000000000".into();
                expired.started_at = 1;
                doc.scans.push(expired);
                Ok(())
            })
            .unwrap();
        Store::default()
            .with_path(&file, false, |doc| {
                assert_eq!(doc.preset, [Check::Events]);
                assert_eq!(doc.scans.len(), 1);
                assert_eq!(lookup(doc, &fixture.id)?.app_version, "fixture");
                Ok(())
            })
            .unwrap();
        fs::write(&file, b"{not JSON").unwrap();
        assert!(store.with_path(&file, true, |_| Ok(())).is_err());
        assert_eq!(fs::read(file).unwrap(), b"{not JSON");
    }

    #[test]
    fn corrupted_document_is_preserved() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("snapshots.json");
        fs::write(&file, b"{not JSON").unwrap();
        assert!(load(&file).is_err());
        assert_eq!(&fs::read(file).unwrap(), b"{not JSON");
    }
}
