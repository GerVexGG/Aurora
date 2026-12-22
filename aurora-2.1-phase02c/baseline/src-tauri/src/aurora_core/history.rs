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
    entries: Vec<Record>,
}
impl Default for Document {
    fn default() -> Self {
        Self {
            version: SCHEMA,
            retention_days: default_days(),
            auto_export: None,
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
        return Err(invalid());
    }
    let value: serde_json::Value = serde_json::from_slice(&bytes).map_err(|_| invalid())?;
    if value
        .get("version")
        .and_then(serde_json::Value::as_u64)
        .is_some_and(|version| version > u64::from(SCHEMA))
    {
        return Err(Error::new(
            "history_schema_newer",
            Category::Unsupported,
            "history",
            "История создана более новой версией AURORA.",
        ));
    }
    let data: Document = serde_json::from_value(value).map_err(|_| invalid())?;
    Ok(Some(data))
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
        if filter
            .module
            .as_deref()
            .is_some_and(|value| !matches!(value, "storage" | "cleanup" | "scripts" | "settings"))
            || filter.query.chars().count() > 120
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
            notice: self.notice.clone(),
        })
    }
    pub fn preferences(&self, days: u32, auto: Option<AutoExport>) -> Result<(), Error> {
        if !(1..=365).contains(&days) {
            return Err(Error::invalid(
                "history",
                "Срок хранения должен быть от 1 до 365 дней.",
            ));
        }
        self.update(|data| {
            data.retention_days = days;
            data.auto_export = auto;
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
