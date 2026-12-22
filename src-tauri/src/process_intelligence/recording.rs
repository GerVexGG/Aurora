use super::history::{Frame, History, Identity, MAX_GAP_MS, PROCESS_LIMIT};
use super::{SOURCE, fail};
use crate::aurora_core::{
    atomic_file,
    contracts::{Category, Error, now},
    operations::validate_id,
};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fs::{self, File, OpenOptions};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};

const SCHEMA: u32 = 1;
const COUNT_LIMIT: usize = 12;
const FILE_LIMIT: u64 = 128 * 1024 * 1024;
const DISK_LIMIT: u64 = 256 * 1024 * 1024;
const HEADER_LIMIT: u64 = 32 * 1024;
const DEFAULT_DAYS: u32 = 30;

#[derive(Clone, Deserialize, Serialize)]
#[serde(tag = "scope", rename_all = "snake_case")]
pub(crate) enum Scope {
    All,
    Processes { targets: Vec<Identity> },
    Application { targets: Vec<Identity> },
}

impl Scope {
    pub fn targets(&self) -> Result<Option<HashSet<Identity>>, Error> {
        match self {
            Self::All => Ok(None),
            Self::Processes { targets } | Self::Application { targets }
                if !targets.is_empty()
                    && targets.len() <= PROCESS_LIMIT
                    && targets.iter().all(|id| id.pid > 0) =>
            {
                Ok(Some(targets.iter().copied().collect()))
            }
            _ => Err(Error::invalid(
                SOURCE,
                "Выберите от 1 до 512 подтверждённых процессов.",
            )),
        }
    }

    pub fn kind(&self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Processes { .. } => "processes",
            Self::Application { .. } => "application",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Completion {
    Completed,
    Stopped,
    Partial,
    StoppedPartial,
}

#[derive(Clone, Deserialize, Serialize)]
pub(crate) struct Metadata {
    pub schema: u32,
    pub id: String,
    pub scope: String,
    pub status: Completion,
    pub started_at: u64,
    pub duration_ms: u64,
    pub frames: usize,
    pub samples: usize,
    pub missing: usize,
    pub dropped_frames: usize,
}

#[derive(Clone, Serialize)]
pub(super) struct Progress {
    pub id: String,
    pub started_at: u64,
    pub duration_ms: u64,
    pub samples: usize,
    pub missing: usize,
    pub frames: usize,
    pub stopping: bool,
}

pub(super) struct Active {
    pub origin: std::time::Instant,
    pub cancelled: std::sync::Arc<std::sync::atomic::AtomicBool>,
    pub scope: Scope,
    pub targets: Option<HashSet<Identity>>,
    pub history: History,
    pub progress: Progress,
}

pub(super) fn estimated_missing_frames(gap: u64) -> usize {
    if gap > MAX_GAP_MS {
        (gap / 1_500).saturating_sub(1) as usize
    } else {
        0
    }
}

impl Active {
    pub fn push(&mut self, frame: &std::sync::Arc<Frame>) {
        if self.progress.stopping || self.cancelled.load(std::sync::atomic::Ordering::Relaxed) {
            return;
        }
        let frame = if let Some(targets) = &self.targets {
            let mut selected = Frame {
                rows: frame
                    .rows
                    .iter()
                    .filter(|row| targets.contains(&row.id))
                    .cloned()
                    .collect(),
                unverified_pids: Vec::new(),
                ..frame.header()
            };
            selected.expected = targets.len();
            selected.omitted = 0;
            selected.fixed_scope = true;
            selected.unavailable = selected.expected - selected.rows.len();
            selected.unverified_pids.extend(
                frame
                    .unverified_pids
                    .iter()
                    .copied()
                    .filter(|pid| targets.iter().any(|id| id.pid == *pid)),
            );
            selected.unverified_pids.shrink_to_fit();
            std::sync::Arc::new(selected)
        } else {
            std::sync::Arc::clone(frame)
        };
        // Timing loss is independent of observed rows. Do not insert artificial frames.
        let gap = self
            .history
            .frames
            .back()
            .map_or(0, |previous| frame.mono_ms.saturating_sub(previous.mono_ms));
        let missing_frames = estimated_missing_frames(gap);
        if missing_frames > 0 {
            self.progress.missing = self
                .progress
                .missing
                .saturating_add(missing_frames.saturating_mul(frame.expected.max(1)));
        }
        self.progress.frames += 1;
        self.progress.samples += frame.rows.len();
        self.progress.missing += frame.unavailable + frame.omitted;
        self.history.push(frame, false);
    }

    pub fn finish(self, duration_ms: u64, stopped: bool) -> (Metadata, History) {
        let partial =
            self.progress.missing > 0 || self.history.dropped > 0 || self.history.samples() == 0;
        let status = match (stopped, partial) {
            (false, false) => Completion::Completed,
            (true, false) => Completion::Stopped,
            (false, true) => Completion::Partial,
            (true, true) => Completion::StoppedPartial,
        };
        let metadata = Metadata {
            schema: SCHEMA,
            id: self.progress.id,
            scope: self.scope.kind().into(),
            status,
            started_at: self.progress.started_at,
            duration_ms,
            frames: self.progress.frames,
            samples: self.history.samples(),
            missing: self.progress.missing,
            dropped_frames: self.history.dropped,
        };
        (metadata, self.history)
    }
}

#[derive(Serialize)]
pub(crate) struct LibraryPage {
    pub records: Vec<Metadata>,
    pub retention_days: u32,
    pub unreadable: usize,
}

pub(super) struct Library {
    root: PathBuf,
    lock: File,
}

impl Library {
    pub fn open(root: PathBuf) -> Result<Self, Error> {
        fs::create_dir_all(&root).map_err(|e| Error::io(SOURCE, &e))?;
        let lock = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(root.join("writer.lock"))
            .map_err(|e| Error::io(SOURCE, &e))?;
        Ok(Self { root, lock })
    }

    fn path(&self, id: &str) -> PathBuf {
        self.root.join(format!("{id}.jsonl"))
    }

    fn days(&self) -> Result<u32, Error> {
        match File::open(self.root.join("retention.txt")) {
            Ok(file) => {
                let mut value = String::new();
                file.take(16)
                    .read_to_string(&mut value)
                    .map_err(|e| Error::io(SOURCE, &e))?;
                value
                    .parse()
                    .ok()
                    .filter(|days| (1..=365).contains(days))
                    .ok_or_else(|| {
                        fail(
                            "recording_preferences",
                            Category::InvalidInput,
                            "Настройки срока хранения повреждены.",
                        )
                    })
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(DEFAULT_DAYS),
            Err(e) => Err(Error::io(SOURCE, &e)),
        }
    }

    fn header(path: &Path) -> Result<(Metadata, BufReader<File>, u64), Error> {
        let file = File::open(path).map_err(|e| Error::io(SOURCE, &e))?;
        let len = file.metadata().map_err(|e| Error::io(SOURCE, &e))?.len();
        if len == 0 || len > FILE_LIMIT {
            return Err(damaged());
        }
        let mut reader = BufReader::new(file);
        let mut line = Vec::new();
        (&mut reader)
            .take(HEADER_LIMIT)
            .read_until(b'\n', &mut line)
            .map_err(|e| Error::io(SOURCE, &e))?;
        let metadata: Metadata = serde_json::from_slice(&line).map_err(|_| damaged())?;
        if !matches!(metadata.scope.as_str(), "all" | "processes" | "application")
            || metadata.schema != SCHEMA
            || line.last() != Some(&b'\n')
            || path.file_stem().and_then(|s| s.to_str()) != Some(metadata.id.as_str())
            || validate_id(&metadata.id).is_err()
        {
            return Err(damaged());
        }
        Ok((metadata, reader, len))
    }

    fn entries(&self) -> Result<(Vec<(Metadata, u64)>, usize), Error> {
        let mut entries = Vec::new();
        let mut unreadable = 0;
        for entry in fs::read_dir(&self.root).map_err(|e| Error::io(SOURCE, &e))? {
            let entry = entry.map_err(|e| Error::io(SOURCE, &e))?;
            if !entry
                .file_type()
                .map_err(|e| Error::io(SOURCE, &e))?
                .is_file()
                || entry.path().extension().and_then(|s| s.to_str()) != Some("jsonl")
            {
                continue;
            }
            match Self::header(&entry.path()) {
                Ok((metadata, _, len)) => entries.push((metadata, len)),
                Err(_) => unreadable += 1,
            }
        }
        entries.sort_by(|(a, _), (b, _)| {
            b.started_at
                .cmp(&a.started_at)
                .then_with(|| a.id.cmp(&b.id))
        });
        Ok((entries, unreadable))
    }

    fn cutoff(days: u32) -> u64 {
        now().saturating_sub(u64::from(days) * 86_400_000)
    }

    fn retain(&self, days: u32, delete: bool) -> Result<LibraryPage, Error> {
        let (entries, unreadable) = self.entries()?;
        let mut records = Vec::new();
        let mut bytes = 0;
        for (metadata, size) in entries {
            if metadata.started_at >= Self::cutoff(days)
                && records.len() < COUNT_LIMIT
                && bytes + size <= DISK_LIMIT
            {
                bytes += size;
                records.push(metadata);
            } else if delete {
                fs::remove_file(self.path(&metadata.id)).map_err(|e| Error::io(SOURCE, &e))?;
            }
        }
        Ok(LibraryPage {
            records,
            retention_days: days,
            unreadable,
        })
    }

    fn transaction<T>(&self, action: impl FnOnce() -> Result<T, Error>) -> Result<T, Error> {
        self.lock.try_lock().map_err(|_| {
            fail(
                "recording_library_locked",
                Category::ResourceBusy,
                "Хранилище записей занято другим экземпляром AURORA.",
            )
        })?;
        let result = action();
        let unlocked = self.lock.unlock().map_err(|e| Error::io(SOURCE, &e));
        result.and_then(|value| unlocked.map(|()| value))
    }

    pub fn list(&self) -> Result<LibraryPage, Error> {
        self.retain(self.days()?, false)
    }

    pub fn settings(&self, days: u32) -> Result<LibraryPage, Error> {
        if !(1..=365).contains(&days) {
            return Err(Error::invalid(
                SOURCE,
                "Срок хранения должен быть от 1 до 365 дней.",
            ));
        }
        self.transaction(|| {
            atomic_file(
                &self.root.join("retention.txt"),
                days.to_string().as_bytes(),
                true,
            )
            .map_err(|e| Error::io(SOURCE, &e))?;
            self.retain(days, true)
        })
    }

    pub fn remove(&self, id: &str) -> Result<(), Error> {
        validate_id(id)?;
        self.transaction(|| fs::remove_file(self.path(id)).map_err(|e| Error::io(SOURCE, &e)))
    }

    pub fn save(
        &self,
        metadata: &Metadata,
        history: &History,
    ) -> Result<Option<&'static str>, Error> {
        validate_id(&metadata.id)?;
        self.transaction(|| {
            let days = self.days()?;
            let mut temp =
                tempfile::NamedTempFile::new_in(&self.root).map_err(|e| Error::io(SOURCE, &e))?;
            {
                let mut output = std::io::BufWriter::new(temp.as_file_mut());
                serde_json::to_writer(&mut output, metadata).map_err(|_| damaged())?;
                output.write_all(b"\n").map_err(|e| Error::io(SOURCE, &e))?;
                for frame in &history.frames {
                    serde_json::to_writer(&mut output, frame.as_ref()).map_err(|_| damaged())?;
                    output.write_all(b"\n").map_err(|e| Error::io(SOURCE, &e))?;
                }
                output.flush().map_err(|e| Error::io(SOURCE, &e))?;
            }
            let file = temp.as_file();
            if file.metadata().map_err(|e| Error::io(SOURCE, &e))?.len() > FILE_LIMIT {
                return Err(fail(
                    "recording_size",
                    Category::InvalidInput,
                    "Запись превышает лимит хранилища.",
                ));
            }
            file.sync_all().map_err(|e| Error::io(SOURCE, &e))?;
            temp.persist_noclobber(self.path(&metadata.id))
                .map_err(|e| Error::io(SOURCE, &e.error))?;
            // Publication succeeded even if old files could not be pruned.
            Ok(self
                .retain(days, true)
                .err()
                .map(|_| "Не удалось удалить записи сверх срока или лимита хранения."))
        })
    }

    pub fn revision(
        &self,
        id: &str,
    ) -> Result<(u64, std::time::SystemTime, std::time::SystemTime), Error> {
        validate_id(id)?;
        if !self.list()?.records.iter().any(|m| m.id == id) {
            return Err(fail(
                "recording_not_found",
                Category::NotFound,
                "Запись недоступна или срок хранения истёк.",
            ));
        }
        let meta =
            fs::symlink_metadata(self.path(id)).map_err(|error| Error::io(SOURCE, &error))?;
        if !meta.is_file() || crate::metadata_is_reparse(&meta) || meta.len() > FILE_LIMIT {
            return Err(damaged());
        }
        Ok((
            meta.len(),
            meta.modified().map_err(|error| Error::io(SOURCE, &error))?,
            meta.created().map_err(|error| Error::io(SOURCE, &error))?,
        ))
    }

    pub fn read(&self, id: &str) -> Result<Vec<Frame>, Error> {
        validate_id(id)?;
        let visible = self.list()?.records.iter().any(|m| m.id == id);
        if !visible {
            return Err(fail(
                "recording_not_found",
                Category::NotFound,
                "Запись недоступна или срок хранения истёк.",
            ));
        }
        let (metadata, mut reader, _) = Self::header(&self.path(id))?;
        let mut frames = Vec::<Frame>::new();
        let mut line = Vec::new();
        let mut rows = 0;
        loop {
            line.clear();
            let len = (&mut reader)
                .take(2 * 1024 * 1024)
                .read_until(b'\n', &mut line)
                .map_err(|e| Error::io(SOURCE, &e))?;
            if len == 0 {
                break;
            }
            if frames.len() >= 640 || line.last() != Some(&b'\n') {
                return Err(damaged());
            }
            let mut frame: Frame = serde_json::from_slice(&line).map_err(|_| damaged())?;
            frame.fixed_scope = metadata.scope != "all";
            rows += frame.rows.len();
            if frame.rows.len() > PROCESS_LIMIT
                || rows > 245_760
                || frames
                    .last()
                    .is_some_and(|p| frame.mono_ms <= p.mono_ms || frame.at <= p.at)
                || frame
                    .rows
                    .iter()
                    .any(|r| r.name.len() > 480 || r.state.len() > 160)
            {
                return Err(damaged());
            }
            frames.push(frame);
        }
        if frames.len() + metadata.dropped_frames != metadata.frames || rows != metadata.samples {
            return Err(damaged());
        }
        Ok(frames)
    }
}

fn damaged() -> Error {
    fail(
        "recording_data",
        Category::InvalidInput,
        "Файл записи повреждён или имеет неподдерживаемую версию.",
    )
}
