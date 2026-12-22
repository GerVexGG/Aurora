use super::{
    check, error,
    scm::{self, Inventory},
};
use crate::aurora_core::{
    atomic_file,
    contracts::{Category, Error, now},
    operations::{Ticket, validate_id},
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::PathBuf,
};

#[derive(Serialize, Deserialize, PartialEq, Eq)]
struct Item {
    state: Option<u32>,
    #[serde(default)]
    state_observed_at: Option<u64>,
    start: Option<u32>,
    delayed: Option<bool>,
    fingerprint: Option<String>,
}
#[derive(Serialize, Deserialize)]
struct Snapshot {
    schema: u32,
    id: String,
    time: u64,
    partial: bool,
    items: BTreeMap<String, Item>,
}
#[derive(Serialize)]
pub(crate) struct Summary {
    id: String,
    time: u64,
    count: usize,
    partial: bool,
}
#[derive(Serialize)]
pub(crate) struct Change {
    name: String,
    kind: &'static str,
    before_state: Option<u32>,
    after_state: Option<u32>,
    before_start: Option<u32>,
    after_start: Option<u32>,
    configuration: Option<bool>,
}
#[derive(Serialize)]
pub(crate) struct Diff {
    changes: Vec<Change>,
    partial: bool,
    rollback: &'static str,
}
fn short(s: &Snapshot) -> Summary {
    Summary {
        id: s.id.clone(),
        time: s.time,
        count: s.items.len(),
        partial: s.partial,
    }
}
fn io(e: std::io::Error) -> Error {
    Error::io("services", &e)
}
fn dir() -> Result<PathBuf, Error> {
    let p = crate::profile::file("service-snapshots-v1").map_err(|_| {
        error(
            "service_profile",
            Category::DependencyUnavailable,
            "Профиль AURORA недоступен.",
        )
    })?;
    fs::create_dir_all(&p).map_err(io)?;
    let meta = fs::symlink_metadata(&p).map_err(io)?;
    if !meta.is_dir() || crate::metadata_is_reparse(&meta) {
        return Err(super::invalid("Каталог снимков недоступен."));
    }
    Ok(p)
}
fn path(dir: &std::path::Path, id: &str) -> Result<PathBuf, Error> {
    validate_id(id)?;
    Ok(dir.join(format!("{id}.json")))
}
fn read(dir: &std::path::Path, id: &str) -> Result<Snapshot, Error> {
    use std::io::Read;
    let p = path(dir, id)?;
    let meta = fs::symlink_metadata(&p).map_err(io)?;
    let invalid = || super::invalid("Формат снимка служб неизвестен.");
    if !meta.is_file() || crate::metadata_is_reparse(&meta) || meta.len() > 4 * 1024 * 1024 {
        return Err(invalid());
    }
    let mut bytes = Vec::new();
    fs::File::open(p)
        .map_err(io)?
        .take(4 * 1024 * 1024 + 1)
        .read_to_end(&mut bytes)
        .map_err(io)?;
    let s: Snapshot = serde_json::from_slice(&bytes).map_err(|_| invalid())?;
    if !matches!(s.schema, 1 | 2) || s.id != id || s.items.len() > 4096 {
        return Err(invalid());
    }
    Ok(s)
}
fn ids(dir: &std::path::Path) -> Result<Vec<String>, Error> {
    Ok(fs::read_dir(dir)
        .map_err(io)?
        .take(128)
        .filter_map(Result::ok)
        .filter_map(|x| {
            let n = x.file_name();
            let id = n.to_str()?.strip_suffix(".json")?;
            validate_id(id).ok()?;
            Some(id.to_owned())
        })
        .collect())
}
pub(super) fn list() -> Result<Vec<Summary>, Error> {
    let p = dir()?;
    let mut rows: Vec<_> = ids(&p)?
        .iter()
        .filter_map(|id| read(&p, id).ok())
        .map(|s| short(&s))
        .collect();
    rows.sort_by_key(|s| std::cmp::Reverse(s.time));
    Ok(rows)
}
pub(super) fn save(inv: &Inventory, ticket: &Ticket) -> Result<Summary, Error> {
    let p = dir()?;
    let lock = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(p.join("snapshots.lock"))
        .map_err(io)?;
    lock.try_lock().map_err(|_| {
        error(
            "service_snapshots_busy",
            Category::ResourceBusy,
            "Снимки уже обновляются.",
        )
    })?;
    if ids(&p)?.len() >= 8 {
        return Err(super::invalid(
            "Хранится восемь снимков. Удалите один снимок.",
        ));
    }
    let manager = scm::manager(false)?;
    let mut out = Snapshot {
        schema: 2,
        id: ticket.id().to_owned(),
        time: now(),
        partial: inv.partial,
        items: BTreeMap::new(),
    };
    for (i, row) in inv.rows.iter().enumerate() {
        check(ticket)?;
        if i.is_multiple_of(24) {
            ticket.progress(
                "Чтение конфигураций для снимка",
                Some((i * 100 / inv.rows.len()) as u8),
            );
        }
        let (mut current, state_observed_at) = match scm::status(&manager, row) {
            Ok(current) => (current, Some(now())),
            Err(_) => {
                out.partial = true;
                (row.clone(), None)
            }
        };
        let details = scm::config(&manager, &mut current, true);
        out.partial |= details.is_err();
        let fingerprint = details
            .ok()
            .and_then(|d| serde_json::to_vec(&d).ok())
            .map(|b| format!("{:x}", Sha256::digest(b)));
        out.items.insert(
            row.name.clone(),
            Item {
                state: state_observed_at.map(|_| current.state),
                state_observed_at,
                start: fingerprint.as_ref().and(current.start),
                delayed: fingerprint.as_ref().and(current.delayed),
                fingerprint,
            },
        );
    }
    let bytes =
        serde_json::to_vec(&out).map_err(|_| super::invalid("Не удалось сохранить снимок."))?;
    ticket.freeze("Запись снимка служб")?;
    atomic_file(&path(&p, &out.id)?, &bytes, false).map_err(io)?;
    Ok(short(&out))
}
pub(super) fn delete(id: &str) -> Result<(), Error> {
    let p = dir()?;
    read(&p, id)?;
    fs::remove_file(path(&p, id)?).map_err(io)
}
fn diff(a: &Snapshot, b: &Snapshot) -> Diff {
    let observed = |snapshot: &Snapshot, item: &Item| {
        if snapshot.schema == 2 && item.state_observed_at.is_some()
            || snapshot.schema == 1 && !snapshot.partial
        {
            item.state
        } else {
            None
        }
    };
    let keys: BTreeSet<_> = a.items.keys().chain(b.items.keys()).collect();
    let changes = keys
        .into_iter()
        .filter_map(|k| {
            let before = a.items.get(k);
            let after = b.items.get(k);
            let before_state = before.and_then(|i| observed(a, i));
            let after_state = after.and_then(|i| observed(b, i));
            let before_start = before.and_then(|i| i.start);
            let after_start = after.and_then(|i| i.start);
            let configuration = before.zip(after).and_then(|(x, y)| {
                x.fingerprint
                    .as_ref()
                    .zip(y.fingerprint.as_ref())
                    .map(|(x, y)| x != y)
            });
            let kind = match (before, after) {
                (None, Some(_)) if !a.partial => "new",
                (Some(_), None) if !b.partial => "missing",
                (Some(x), Some(y))
                    if (before_start.is_some()
                        && after_start.is_some()
                        && before_start != after_start)
                        || x.delayed.zip(y.delayed).is_some_and(|(a, b)| a != b) =>
                {
                    "startup"
                }
                (Some(_), Some(_)) if configuration == Some(true) => "configuration",
                (Some(_), Some(_))
                    if before_state.zip(after_state).is_some_and(|(a, b)| a != b) =>
                {
                    "runtime"
                }
                _ => return None,
            };
            Some(Change {
                name: k.clone(),
                kind,
                before_state,
                after_state,
                before_start,
                after_start,
                configuration,
            })
        })
        .collect();
    Diff {
        changes,
        partial: a.partial || b.partial,
        rollback: "unavailable",
    }
}
pub(super) fn compare(a: &str, b: &str) -> Result<Diff, Error> {
    let p = dir()?;
    Ok(diff(&read(&p, a)?, &read(&p, b)?))
}
#[test]
fn runtime_is_distinct_from_config_and_rollback_is_unavailable() {
    let item = |state, start| Item {
        state: Some(state),
        state_observed_at: Some(10),
        start: Some(start),
        delayed: Some(false),
        fingerprint: Some("same".into()),
    };
    let snap = |item| Snapshot {
        schema: 2,
        id: String::new(),
        time: 0,
        partial: false,
        items: BTreeMap::from([("demo".into(), item)]),
    };
    let a = snap(item(1, 3));
    assert_eq!(diff(&a, &snap(item(4, 3))).changes[0].kind, "runtime");
    assert_eq!(diff(&a, &snap(item(4, 4))).changes[0].kind, "startup");
    assert_eq!(diff(&a, &snap(item(4, 4))).rollback, "unavailable");
    let unavailable = Item {
        state_observed_at: None,
        ..item(4, 3)
    };
    assert!(diff(&a, &snap(unavailable)).changes.is_empty());
    let legacy = Snapshot {
        schema: 1,
        partial: true,
        ..snap(item(4, 3))
    };
    assert!(diff(&a, &legacy).changes.is_empty());
}
