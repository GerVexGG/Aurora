use super::contracts::*;
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::{Mutex, MutexGuard},
};

const SCHEMA: u32 = 1;
const MAX_RECORDS: usize = 500;
const MAX_BYTES: u64 = 4 * 1024 * 1024;
const DAY: u64 = 86_400_000;

fn default_days() -> u32 {
    30
}

#[derive(Clone, Deserialize, Serialize)]
struct Document {
    #[serde(default)]
    version: u32,
    #[serde(default = "default_days")]
    retention_days: u32,
    #[serde(default)]
    auto_export: Option<AutoExport>,
    #[serde(default)]
    last_auto_export: Option<AutoExportResult>,
    #[serde(default)]
    entries: Vec<Record>,
}
impl Default for Document {
    fn default() -> Self {
        Self {
            version: SCHEMA,
            retention_days: default_days(),
            auto_export: None,
            last_auto_export: None,
            entries: Vec::new(),
        }
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub(crate) struct Filter {
    pub query: String,
    pub module: Option<String>,
    pub status: Option<Status>,
    pub from: Option<u64>,
    pub to: Option<u64>,
    pub offset: usize,
    pub limit: Option<usize>,
}

#[derive(Serialize)]
pub(crate) struct Page {
    pub items: Vec<Operation>,
    pub total: usize,
    pub retention_days: u32,
    pub auto_export: Option<AutoExport>,
    pub last_auto_export: Option<AutoExportResult>,
    pub notice: Option<String>,
}

pub(crate) struct History {
    path: PathBuf,
    data: Mutex<Document>,
    notice: Option<String>,
    _profile_lock: File,
}

fn internal() -> Error {
    Error::new(
        "history_lock",
        Category::InternalError,
        "history",
        "История операций недоступна.",
    )
}
fn size_limit() -> Error {
    Error::new(
        "history_size_limit",
        Category::InvalidInput,
        "history",
        "Документ истории превышает предел 4 МиБ. Существующий файл сохранён.",
    )
}
fn disk(error: std::io::Error) -> Error {
    Error::io("history", &error)
}

pub(crate) fn atomic_file(path: &Path, bytes: &[u8], replace: bool) -> Result<(), std::io::Error> {
    let parent = path.parent().ok_or(std::io::ErrorKind::InvalidInput)?;
    let mut temp = tempfile::NamedTempFile::new_in(parent)?;
    temp.write_all(bytes)?;
    temp.as_file().sync_all()?;
    if replace {
        temp.persist(path).map_err(|error| error.error)?;
    } else {
        temp.persist_noclobber(path).map_err(|error| error.error)?;
    }
    Ok(())
}

fn prune(data: &mut Document, timestamp: u64) {
    let threshold = timestamp.saturating_sub(u64::from(data.retention_days) * DAY);
    data.entries.retain(|entry| {
        !entry.operation.status.terminal()
            || entry.operation.rollback == RollbackState::InProgress
            || entry
                .operation
                .finished_at
                .unwrap_or(entry.operation.created_at)
                >= threshold
    });
    let excess = data
        .entries
        .iter()
        .filter(|entry| {
            entry.operation.status.terminal()
                && entry.operation.rollback != RollbackState::InProgress
        })
        .count()
        .saturating_sub(MAX_RECORDS);
    let mut removed = 0;
    data.entries.retain(|entry| {
        let remove = removed < excess
            && entry.operation.status.terminal()
            && entry.operation.rollback != RollbackState::InProgress;
        removed += usize::from(remove);
        !remove
    });
}

fn read(path: &Path) -> Result<Option<Document>, Error> {
    let source = match File::open(path) {
        Ok(file) => file,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(disk(err)),
    };
    let invalid = || {
        Error::new(
            "history_corrupt",
            Category::InvalidInput,
            "history",
            "Файл истории повреждён.",
        )
    };
    let mut bytes = Vec::new();
    source
        .take(MAX_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(disk)?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err(size_limit());
    }
    #[derive(Deserialize)]
    struct VersionOnly {
        version: u64,
    }

    let newer = || {
        Error::new(
            "history_schema_newer",
            Category::Unsupported,
            "history",
            "История создана более новой версией AURORA.",
        )
    };
    match serde_json::from_slice::<Document>(&bytes) {
        Ok(data) if data.version > SCHEMA => Err(newer()),
        Ok(data) => Ok(Some(data)),
        Err(_)
            if serde_json::from_slice::<VersionOnly>(&bytes)
                .is_ok_and(|value| value.version > u64::from(SCHEMA)) =>
        {
            Err(newer())
        }
        Err(_) => Err(invalid()),
    }
}

impl History {
    pub fn open(path: PathBuf) -> Result<Self, Error> {
        fs::create_dir_all(path.parent().ok_or_else(internal)?).map_err(disk)?;
        let lock = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(path.with_extension("lock"))
            .map_err(disk)?;
        lock.try_lock().map_err(|_| {
            Error::new(
                "history_profile_busy",
                Category::ResourceBusy,
                "history",
                "История этого профиля открыта в другом экземпляре AURORA.",
            )
        })?;
        let mut notice = None;
        let mut data = match read(&path) {
            Ok(Some(data)) => data,
            Ok(None) => Document::default(),
            Err(error) if error.code == "history_corrupt" => {
                let backup =
                    path.with_extension(format!("corrupt-{}-{}.json", now(), std::process::id()));
                fs::rename(&path, backup).map_err(disk)?;
                notice =
                    Some("Повреждённая история сохранена отдельно. Создана новая история.".into());
                Document::default()
            }
            Err(error) => return Err(error),
        };
        let mut dirty = data.version != SCHEMA || notice.is_some();
        data.version = SCHEMA;
        data.retention_days = data.retention_days.clamp(1, 365);
        let timestamp = now();
        for entry in &mut data.entries {
            if entry.schema == 0 {
                entry.schema = SCHEMA;
                dirty = true;
            }
            let item = &mut entry.operation;
            if !item.status.terminal() {
                item.status = Status::Interrupted;
                item.finished_at = Some(timestamp);
                item.can_cancel = false;
                item.stage = "Предыдущий запуск прервался".into();
                if entry.undo.is_some() {
                    item.rollback = RollbackState::Conflict;
                }
                dirty = true;
            }
            if item.rollback == RollbackState::InProgress {
                item.rollback = RollbackState::Conflict;
                dirty = true;
            }
        }
        let before = data.entries.len();
        prune(&mut data, timestamp);
        let history = Self {
            path,
            data: Mutex::new(data),
            notice,
            _profile_lock: lock,
        };
        let guard = history.lock()?;
        if dirty || before != guard.entries.len() {
            history.save(&guard)?;
        }
        drop(guard);
        Ok(history)
    }

    fn lock(&self) -> Result<MutexGuard<'_, Document>, Error> {
        self.data.lock().map_err(|_| internal())
    }
    fn save(&self, data: &Document) -> Result<(), Error> {
        let bytes = serde_json::to_vec(data).map_err(|_| internal())?;
        if bytes.len() as u64 > MAX_BYTES {
            return Err(size_limit());
        }
        atomic_file(&self.path, &bytes, true).map_err(disk)
    }
    fn update<T>(
        &self,
        action: impl FnOnce(&mut Document) -> Result<T, Error>,
    ) -> Result<T, Error> {
        let mut guard = self.lock()?;
        let mut next = guard.clone();
        let value = action(&mut next)?;
        prune(&mut next, now());
        self.save(&next)?;
        *guard = next;
        Ok(value)
    }

    pub fn put(&self, operation: Operation, undo: Option<Undo>) -> Result<(), Error> {
        self.update(|data| {
            if let Some(record) = data
                .entries
                .iter_mut()
                .find(|r| r.operation.id == operation.id)
            {
                record.operation = operation;
                if undo.is_some() {
                    record.undo = undo;
                }
            } else {
                data.entries.push(Record {
                    schema: SCHEMA,
                    operation,
                    undo,
                });
            }
            Ok(())
        })
    }

    pub fn get(&self, id: &str) -> Result<Record, Error> {
        self.lock()?
            .entries
            .iter()
            .find(|r| r.operation.id == id)
            .cloned()
            .ok_or_else(|| {
                Error::new(
                    "history_not_found",
                    Category::NotFound,
                    "history",
                    "Запись не найдена.",
                )
            })
    }

    pub fn rollback_state(&self, id: &str, state: RollbackState) -> Result<(), Error> {
        self.update(|data| {
            let entry = data
                .entries
                .iter_mut()
                .find(|r| r.operation.id == id)
                .ok_or_else(|| {
                    Error::new(
                        "history_not_found",
                        Category::NotFound,
                        "history",
                        "Запись не найдена.",
                    )
                })?;
            entry.operation.rollback = state;
            Ok(())
        })
    }

    pub fn page(&self, filter: Filter) -> Result<Page, Error> {
        if filter.module.as_deref().is_some_and(|value| {
            !matches!(
                value,
                "services"
                    | "apps"
                    | "processes"
                    | "diagnostics"
                    | "toolbox"
                    | "network"
                    | "storage"
                    | "cleanup"
                    | "scripts"
                    | "settings"
            )
        }) || filter.query.chars().count() > 120
            || filter.limit.is_some_and(|n| !(1..=50).contains(&n))
            || matches!((filter.from, filter.to), (Some(from), Some(to)) if from > to)
        {
            return Err(Error::invalid(
                "history",
                "Неверные параметры поиска или страницы.",
            ));
        }
        let data = self.lock()?;
        let threshold = now().saturating_sub(u64::from(data.retention_days) * DAY);
        let query = filter.query.trim().to_lowercase();
        let mut items: Vec<&Operation> = data
            .entries
            .iter()
            .map(|r| &r.operation)
            .filter(|op| {
                op.status.terminal()
                    && (op.rollback == RollbackState::InProgress
                        || op.finished_at.unwrap_or(op.created_at) >= threshold)
                    && filter.module.as_ref().is_none_or(|name| name == &op.module)
                    && filter.status.is_none_or(|status| status == op.status)
                    && filter.from.is_none_or(|from| op.created_at >= from)
                    && filter.to.is_none_or(|to| op.created_at <= to)
                    && (query.is_empty() || op.title.to_lowercase().contains(&query))
            })
            .collect();
        items.sort_by(|left, right| {
            right
                .created_at
                .cmp(&left.created_at)
                .then_with(|| right.id.cmp(&left.id))
        });
        Ok(Page {
            total: items.len(),
            items: items
                .into_iter()
                .skip(filter.offset)
                .take(filter.limit.unwrap_or(25))
                .cloned()
                .collect(),
            retention_days: data.retention_days,
            auto_export: data.auto_export.clone(),
            last_auto_export: data.last_auto_export.clone(),
            notice: self.notice.clone(),
        })
    }
    pub fn preferences(&self, days: u32, auto: Option<AutoExport>) -> Result<(), Error> {
        self.update_preferences(Some(days), Some(auto))
    }
    pub fn update_preferences(
        &self,
        days: Option<u32>,
        auto: Option<Option<AutoExport>>,
    ) -> Result<(), Error> {
        if days.is_some_and(|value| !(1..=365).contains(&value)) {
            return Err(Error::invalid(
                "history",
                "Срок хранения должен быть от 1 до 365 дней.",
            ));
        }
        if let Some(Some(config)) = &auto {
            config.validate()?;
        }
        self.update(|data| {
            if let Some(days) = days {
                data.retention_days = days;
            }
            if let Some(auto) = auto {
                data.auto_export = auto;
            }
            Ok(())
        })
    }
    pub fn record_auto_export(&self, result: AutoExportResult) -> Result<(), Error> {
        self.update(|data| {
            if data
                .last_auto_export
                .as_ref()
                .is_none_or(|old| old.at <= result.at)
            {
                data.last_auto_export = Some(result);
            }
            Ok(())
        })
    }
    pub fn auto_export(&self) -> Option<AutoExport> {
        self.lock().ok().and_then(|data| data.auto_export.clone())
    }
    pub fn clear(&self) -> Result<(), Error> {
        self.update(|data| {
            data.entries.retain(|r| {
                !r.operation.status.terminal() || r.operation.rollback == RollbackState::InProgress
            });
            Ok(())
        })
    }
}

#[cfg(test)]
mod size_tests {
    use super::*;

    #[test]
    fn history_size_boundary_preserves_existing_data_on_failed_save() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("history.json");
        let history = History::open(path.clone()).unwrap();
        let mut doc = Document::default();
        doc.last_auto_export = Some(AutoExportResult {
            at: 1,
            path: None,
            error: Some(String::new()),
        });
        let base_size = serde_json::to_vec(&doc).unwrap().len();
        let last = doc
            .last_auto_export
            .as_mut()
            .unwrap()
            .error
            .as_mut()
            .unwrap();
        *last = "a".repeat(MAX_BYTES as usize - base_size);
        history.save(&doc).unwrap();
        let before = fs::read(&path).unwrap();
        assert_eq!(before.len() as u64, MAX_BYTES);
        assert_eq!(
            read(&path).unwrap().unwrap().last_auto_export.unwrap().at,
            1
        );
        doc.last_auto_export
            .as_mut()
            .unwrap()
            .error
            .as_mut()
            .unwrap()
            .push('x');
        assert_eq!(history.save(&doc).unwrap_err().code, "history_size_limit");
        assert_eq!(fs::read(&path).unwrap(), before);
    }
}

#[test]
#[ignore = "explicit synthetic Phase 08B.4 performance measurement"]
fn phase_08b4_history_profile() {
    for count in [100, 1000, 5000] {
        for trial in 0..7 {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("history.json");
            let timestamp = now();
            let mut doc = Document::default();
            for id in 0..count {
                doc.entries.push(Record {
                    schema: SCHEMA,
                    undo: None,
                    operation: Operation {
                        id: format!("{id:016x}"),
                        module: "storage".into(),
                        kind: Kind::StorageScan,
                        title: "Synthetic storage operation".into(),
                        created_at: timestamp,
                        started_at: Some(timestamp),
                        finished_at: Some(timestamp),
                        status: Status::Completed,
                        progress: Some(100),
                        stage: "Complete".into(),
                        can_cancel: false,
                        result: Some(Outcome::counts("Synthetic summary", 10000, 0, None)),
                        error: None,
                        warnings: vec![],
                        rollback: RollbackState::Unavailable,
                    },
                });
            }
            let raw = serde_json::to_vec(&doc).unwrap();
            fs::write(&path, &raw).unwrap();
            let time = std::time::Instant::now();
            let history = History::open(path).unwrap();
            let open_us = time.elapsed().as_micros();
            let view = |offset| Filter {
                query: "synthetic".into(),
                offset,
                limit: Some(25),
                ..Default::default()
            };
            let time = std::time::Instant::now();
            let first = history.page(view(0)).unwrap();
            let filter_us = time.elapsed().as_micros();
            let time = std::time::Instant::now();
            let next = history.page(view(25)).unwrap();
            let page_us = time.elapsed().as_micros();
            assert_eq!(first.total, count.min(MAX_RECORDS));
            assert_eq!(next.items.len(), 25);
            let time = std::time::Instant::now();
            history
                .put(doc.entries.last().unwrap().operation.clone(), None)
                .unwrap();
            let write_us = time.elapsed().as_micros();
            println!(
                "08B4_HISTORY {count},{trial},{},{},{open_us},{filter_us},{page_us},{write_us}",
                raw.len(),
                first.total
            );
        }
    }
}
