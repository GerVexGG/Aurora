use super::{
    error,
    inventory::{self, Entry, Inventory, LIMIT},
};
use crate::aurora_core::{
    contracts::{Category, Error, now},
    operations::{Ticket, validate_id},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    path::PathBuf,
};

const MAX_SNAPSHOTS: usize = 8;
const MAX_BYTES: u64 = 12 * 1024 * 1024;

#[derive(Clone, Deserialize, Serialize)]
struct Item {
    name: String,
    publisher: Option<String>,
    version: Option<String>,
    fingerprint: String,
}
#[derive(Clone, Deserialize, Serialize)]
struct Snapshot {
    schema: u32,
    id: String,
    created_at: u64,
    partial: bool,
    entries: BTreeMap<String, Item>,
}
#[derive(Serialize)]
pub(crate) struct Summary {
    id: String,
    created_at: u64,
    count: usize,
    partial: bool,
}
impl Snapshot {
    fn summary(&self) -> Summary {
        Summary {
            id: self.id.clone(),
            created_at: self.created_at,
            count: self.entries.len(),
            partial: self.partial,
        }
    }
}

#[derive(Serialize)]
pub(super) struct Change {
    kind: &'static str,
    name: String,
    publisher: Option<String>,
    before: Option<String>,
    after: Option<String>,
    metadata_changed: bool,
}
#[derive(Serialize)]
pub(crate) struct Comparison {
    partial: bool,
    changes: Vec<Change>,
}

fn directory() -> Result<PathBuf, Error> {
    let dir = crate::profile::file("app-snapshots-v1").map_err(|_| {
        error(
            "apps_profile",
            Category::DependencyUnavailable,
            "Профиль AURORA недоступен.",
        )
    })?;
    fs::create_dir_all(&dir).map_err(io_error)?;
    let meta = fs::symlink_metadata(&dir).map_err(io_error)?;
    if !meta.is_dir() || crate::metadata_is_reparse(&meta) {
        return Err(error(
            "apps_snapshot_dir",
            Category::Unsupported,
            "Хранилище снимков должно быть обычным локальным каталогом.",
        ));
    }
    Ok(dir)
}

fn io_error(e: std::io::Error) -> Error {
    Error::io("apps", &e)
}
fn invalid() -> Error {
    error(
        "apps_snapshot_invalid",
        Category::Conflict,
        "Снимок повреждён или имеет неизвестный формат.",
    )
}

fn read(dir: &std::path::Path, id: &str) -> Result<Snapshot, Error> {
    validate_id(id)?;
    let path = dir.join(format!("{id}.json"));
    let meta = fs::symlink_metadata(&path).map_err(io_error)?;
    if !meta.is_file() || crate::metadata_is_reparse(&meta) || meta.len() > MAX_BYTES {
        return Err(invalid());
    }
    let mut bytes = Vec::new();
    File::open(&path)
        .map_err(io_error)?
        .take(MAX_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(io_error)?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err(invalid());
    }
    let snap: Snapshot = serde_json::from_slice(&bytes).map_err(|_| invalid())?;
    if !matches!(snap.schema, 1 | 2) || snap.id != id || snap.entries.len() > LIMIT {
        return Err(invalid());
    }
    Ok(snap)
}

fn names(dir: &std::path::Path) -> Result<Vec<String>, Error> {
    let mut ids = Vec::new();
    for item in fs::read_dir(dir).map_err(io_error)?.take(256) {
        let entry = item.map_err(io_error)?;
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if let Some(id) = name.strip_suffix(".json")
            && validate_id(id).is_ok()
        {
            ids.push(id.to_string());
        }
    }
    Ok(ids)
}
pub(super) fn list() -> Result<Vec<Summary>, Error> {
    let dir = directory()?;
    let mut data: Vec<_> = names(&dir)?
        .into_iter()
        .filter_map(|id| read(&dir, &id).ok())
        .map(|s| s.summary())
        .collect();
    data.sort_by_key(|s| std::cmp::Reverse(s.created_at));
    Ok(data)
}

fn item(row: &Entry) -> Item {
    let mut metadata = row.clone();
    metadata.version = None;
    let bytes = serde_json::to_string(&metadata).expect("serializable inventory entry");
    Item {
        name: row.name.clone(),
        publisher: row.publisher.clone(),
        version: row.version.clone(),
        fingerprint: inventory::id(&[&bytes]),
    }
}

pub(super) fn create(entries: &Inventory, ticket: &Ticket) -> Result<Summary, Error> {
    let dir = directory()?;
    let lock = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(dir.join("snapshots.lock"))
        .map_err(io_error)?;
    lock.try_lock().map_err(|_| {
        error(
            "apps_snapshot_busy",
            Category::ResourceBusy,
            "Снимки сейчас обновляются в другом экземпляре.",
        )
    })?;
    if names(&dir)?.len() >= MAX_SNAPSHOTS {
        return Err(error(
            "apps_snapshot_limit",
            Category::ResourceBusy,
            "Сохранено восемь снимков. Удалите один из существующих снимков.",
        ));
    }
    let mut snapshot = Snapshot {
        schema: 2,
        id: ticket.id().into(),
        created_at: now(),
        partial: entries.partial(),
        entries: BTreeMap::new(),
    };
    for row in &entries.entries {
        inventory::cancelled(ticket)?;
        snapshot.entries.insert(row.id.clone(), item(row));
    }
    let mut tmp = tempfile::NamedTempFile::new_in(&dir).map_err(io_error)?;
    let bytes = serde_json::to_vec(&snapshot).map_err(|_| invalid())?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err(invalid());
    }
    tmp.write_all(&bytes).map_err(io_error)?;
    tmp.as_file().sync_all().map_err(io_error)?;
    ticket.freeze("Сохранение снимка приложений")?;
    tmp.persist_noclobber(dir.join(format!("{}.json", snapshot.id)))
        .map_err(|e| io_error(e.error))?;
    Ok(snapshot.summary())
}

pub(super) fn delete(id: &str) -> Result<(), Error> {
    let dir = directory()?;
    read(&dir, id)?;
    fs::remove_file(dir.join(format!("{id}.json"))).map_err(io_error)
}

fn diff(a: &Snapshot, b: &Snapshot) -> Comparison {
    let complete = |s: &Snapshot| s.schema == 2 && !s.partial;
    let mut changes = Vec::new();
    for (id, before) in &a.entries {
        let after = b.entries.get(id);
        let (kind, active) = match after {
            None if complete(b) => ("missing", before),
            Some(after) if before.version != after.version => ("version", after),
            Some(after) if before.fingerprint != after.fingerprint => ("metadata", after),
            _ => continue,
        };
        changes.push(Change {
            kind,
            name: active.name.clone(),
            publisher: active.publisher.clone(),
            before: before.version.clone(),
            after: after.and_then(|v| v.version.clone()),
            metadata_changed: after.is_some_and(|v| v.fingerprint != before.fingerprint),
        });
    }
    changes.extend(
        b.entries
            .iter()
            .filter(|(id, _)| complete(a) && !a.entries.contains_key(*id))
            .map(|(_, entry)| Change {
                kind: "new",
                name: entry.name.clone(),
                publisher: entry.publisher.clone(),
                before: None,
                after: entry.version.clone(),
                metadata_changed: false,
            }),
    );
    changes.sort_by(|a, b| a.name.cmp(&b.name).then_with(|| a.kind.cmp(b.kind)));
    Comparison {
        partial: !complete(a) || !complete(b),
        changes,
    }
}
pub(super) fn compare(first: &str, second: &str) -> Result<Comparison, Error> {
    let dir = directory()?;
    Ok(diff(&read(&dir, first)?, &read(&dir, second)?))
}

#[test]
fn snapshot_reports_disappearance_without_inventing_uninstall_and_compares_versions() {
    let snap = |entries| Snapshot {
        schema: 2,
        id: String::new(),
        created_at: 0,
        partial: false,
        entries,
    };
    let row = |name: &str, version: &str, fingerprint: &str| Item {
        name: name.into(),
        publisher: None,
        version: Some(version.into()),
        fingerprint: fingerprint.into(),
    };
    let a = snap(BTreeMap::from([
        ("a".into(), row("А", "1", "v")),
        ("b".into(), row("Б", "1", "v")),
        ("c".into(), row("В", "1", "v")),
    ]));
    let b = snap(BTreeMap::from([
        ("a".into(), row("А", "2", "q")),
        ("c".into(), row("В", "1", "q")),
        ("d".into(), row("Г", "1", "v")),
    ]));
    let result = diff(&a, &b);
    assert_eq!(
        result.changes.iter().map(|x| x.kind).collect::<Vec<_>>(),
        ["version", "missing", "metadata", "new"]
    );
    assert!(result.changes[0].metadata_changed);
    let partial = Snapshot {
        partial: true,
        ..b.clone()
    };
    let result = diff(&a, &partial);
    assert!(result.partial);
    assert!(result.changes.iter().all(|change| change.kind != "missing"));
    let legacy = Snapshot { schema: 1, ..b };
    assert!(
        diff(&a, &legacy)
            .changes
            .iter()
            .all(|change| change.kind != "missing")
    );
}
