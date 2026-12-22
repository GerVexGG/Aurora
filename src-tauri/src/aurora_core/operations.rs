use super::{contracts::*, history::History, reports};
use std::{
    collections::VecDeque,
    path::PathBuf,
    sync::{
        Arc, Condvar, Mutex, MutexGuard, OnceLock,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const MAX_HEAVY: usize = 2;
const RECENT: usize = 12;
static NEXT: AtomicU64 = AtomicU64::new(1);

type Notify = Arc<dyn Fn() + Send + Sync>;

struct Job {
    op: Operation,
    token: Arc<AtomicBool>,
    notification_at: Option<Instant>,
}

#[derive(Default)]
struct State {
    active: VecDeque<Job>,
    recent: VecDeque<Operation>,
    stopped: bool,
    finishing: usize,
}

pub(crate) struct Core {
    state: Mutex<State>,
    ready: Condvar,
    history_path: Option<PathBuf>,
    history: OnceLock<History>,
    history_error: Mutex<Option<(Instant, Error)>>,
}

#[derive(Clone)]
pub(crate) struct Ticket {
    core: Arc<Core>,
    id: String,
    token: Arc<AtomicBool>,
    notify: Notify,
    deadline: Option<Instant>,
}

pub(crate) struct Done<T> {
    pub value: T,
    pub result: Outcome,
    pub warnings: Vec<String>,
}

impl<T> Done<T> {
    pub fn new(value: T, result: Outcome) -> Self {
        Self {
            value,
            result,
            warnings: Vec::new(),
        }
    }
}

pub(crate) struct Failure {
    pub error: Error,
    pub legacy: Option<String>,
}
impl From<Error> for Failure {
    fn from(error: Error) -> Self {
        Self {
            error,
            legacy: None,
        }
    }
}
impl Failure {
    pub fn legacy(error: Error, message: String) -> Self {
        Self {
            error,
            legacy: Some(message),
        }
    }
    pub fn old_message(self) -> String {
        self.legacy.unwrap_or(self.error.message)
    }
}

fn internal() -> Error {
    Error::new(
        "operations_lock",
        Category::InternalError,
        "operations",
        "Состояние операций недоступно.",
    )
}

fn missing() -> Error {
    Error::new(
        "operation_not_found",
        Category::NotFound,
        "operations",
        "Операция не найдена.",
    )
}

pub(crate) fn validate_id(id: &str) -> Result<(), Error> {
    if !(12..=64).contains(&id.len()) || !id.bytes().all(|b| b == b'-' || b.is_ascii_hexdigit()) {
        return Err(Error::invalid(
            "operations",
            "Неверный идентификатор операции.",
        ));
    }
    Ok(())
}

impl Core {
    pub fn new(history_path: Option<PathBuf>) -> Self {
        Self {
            state: Mutex::new(State::default()),
            ready: Condvar::new(),
            history_path,
            history: OnceLock::new(),
            history_error: Mutex::new(None),
        }
    }

    pub fn history(&self) -> Result<&History, Error> {
        self.history_at(Instant::now())
    }

    pub(super) fn history_at(&self, current: Instant) -> Result<&History, Error> {
        if let Some(history) = self.history.get() {
            return Ok(history);
        }
        let path = self.history_path.as_ref().ok_or_else(|| {
            Error::new(
                "history_profile",
                Category::DependencyUnavailable,
                "history",
                "Путь к профилю AURORA недоступен.",
            )
        })?;
        let mut failed = self.history_error.lock().map_err(|_| internal())?;
        if let Some(history) = self.history.get() {
            return Ok(history);
        }
        if let Some((at, error)) = failed.as_ref()
            && (!error.retryable
                || current.saturating_duration_since(*at) < Duration::from_millis(250))
        {
            return Err(error.clone());
        }
        match History::open(path.clone()) {
            Ok(history) => {
                *failed = None;
                Ok(self.history.get_or_init(|| history))
            }
            Err(error) => {
                *failed = Some((current, error.clone()));
                Err(error)
            }
        }
    }

    fn lock(&self) -> Result<MutexGuard<'_, State>, Error> {
        self.state.lock().map_err(|_| internal())
    }

    pub fn list(&self) -> Result<Vec<Operation>, Error> {
        let state = self.lock()?;
        Ok(state
            .active
            .iter()
            .map(|job| job.op.clone())
            .chain(state.recent.iter().rev().cloned())
            .collect())
    }

    fn enqueue(
        self: &Arc<Self>,
        kind: Kind,
        cancel: bool,
        notify: Notify,
    ) -> Result<(Ticket, Operation), Error> {
        let mut state = self.lock()?;
        if state.stopped {
            return Err(Error::new(
                "application_closing",
                Category::ResourceBusy,
                "operations",
                "AURORA завершает работу.",
            ));
        }
        if state.active.iter().any(|job| job.op.kind.conflicts(kind)) {
            return Err(Error::new(
                "operation_conflict",
                Category::ResourceBusy,
                kind.names().0,
                "Операция этого типа уже выполняется или поставлена в очередь.",
            ));
        }
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let id = format!(
            "{nonce:x}-{:x}-{:x}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        );
        let (module, title) = kind.names();
        let op = Operation {
            id: id.clone(),
            module: module.into(),
            kind,
            title: title.into(),
            status: Status::Queued,
            created_at: now(),
            started_at: None,
            finished_at: None,
            progress: None,
            stage: "Ожидание запуска".into(),
            can_cancel: cancel,
            result: None,
            error: None,
            warnings: Vec::new(),
            rollback: RollbackState::Unavailable,
        };
        let token = Arc::new(AtomicBool::new(false));
        state.active.push_back(Job {
            op: op.clone(),
            token: token.clone(),
            notification_at: None,
        });
        drop(state);
        notify();
        Ok((
            Ticket {
                deadline: None,
                core: self.clone(),
                id,
                token,
                notify,
            },
            op,
        ))
    }

    fn start(&self, ticket: &Ticket) -> Result<Operation, Error> {
        let mut state = self.lock()?;
        loop {
            let job = state
                .active
                .iter()
                .find(|job| job.op.id == ticket.id)
                .ok_or_else(missing)?;
            if state.stopped || job.token.load(Ordering::Acquire) {
                return Err(Error::cancelled(&job.op.module));
            }
            let full = state
                .active
                .iter()
                .filter(|j| {
                    j.op.kind.heavy()
                        && matches!(j.op.status, Status::Running | Status::Cancelling)
                        && j.op.started_at.is_some()
                })
                .count()
                >= MAX_HEAVY;
            let first_heavy = state
                .active
                .iter()
                .find(|j| j.op.kind.heavy() && j.op.status == Status::Queued);
            if !job.op.kind.heavy() || (!full && first_heavy.is_some_and(|j| j.op.id == ticket.id))
            {
                let job = state
                    .active
                    .iter_mut()
                    .find(|j| j.op.id == ticket.id)
                    .ok_or_else(missing)?;
                job.op.status = Status::Running;
                job.op.stage = "Подготовка".into();
                job.op.started_at = Some(now());
                let snapshot = job.op.clone();
                drop(state);
                (ticket.notify)();
                return Ok(snapshot);
            }
            state = self.ready.wait(state).map_err(|_| internal())?;
        }
    }

    pub fn cancel(&self, id: &str, notify: &dyn Fn()) -> Result<(), Error> {
        validate_id(id)?;
        let mut state = self.lock()?;
        let job = state
            .active
            .iter_mut()
            .find(|j| j.op.id == id)
            .ok_or_else(missing)?;
        if job.op.status == Status::Cancelling {
            return Ok(());
        }
        if !job.op.can_cancel {
            return Err(Error::new(
                "cancellation_unavailable",
                Category::Conflict,
                &job.op.module,
                "Текущий этап нельзя безопасно прервать.",
            ));
        }
        job.token.store(true, Ordering::Release);
        job.op.can_cancel = false;
        job.op.status = Status::Cancelling;
        job.op.stage = "Остановка".into();
        self.ready.notify_all();
        drop(state);
        notify();
        Ok(())
    }

    pub fn cancel_kind(&self, kind: Kind, notify: &dyn Fn()) -> Result<bool, Error> {
        let id = self
            .lock()?
            .active
            .iter()
            .find(|job| job.op.kind == kind)
            .map(|job| job.op.id.clone());
        if let Some(id) = id {
            match self.cancel(&id, notify) {
                Ok(()) => return Ok(true),
                Err(error) if error.category == Category::NotFound => return Ok(false),
                Err(error) => return Err(error),
            }
        }
        Ok(false)
    }

    pub fn run<T>(
        self: &Arc<Self>,
        kind: Kind,
        cancellable: bool,
        notify: Notify,
        action: impl FnOnce(&Ticket) -> Result<Done<T>, Failure>,
    ) -> Result<T, Failure> {
        let (ticket, initial) = self.enqueue(kind, cancellable, notify)?;
        let mut history_failed = self
            .history()
            .and_then(|history| history.put(initial, None))
            .is_err();
        let result = self
            .start(&ticket)
            .map_err(Failure::from)
            .and_then(|started| {
                history_failed |= self
                    .history()
                    .and_then(|history| history.put(started, None))
                    .is_err();
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| action(&ticket)))
                    .unwrap_or_else(|_| {
                        Err(Error::new(
                            "worker_panicked",
                            Category::InternalError,
                            kind.names().0,
                            "Фоновая задача аварийно завершилась.",
                        )
                        .into())
                    })
            });
        let result = result.and_then(|mut done| {
            match ticket.freeze("Фиксация итога") {
                Ok(()) => Ok(done),
                Err(error) if error.category == Category::Cancelled && done.result.processed > 0 => {
                    done.warnings.push("Получен результат после запроса отмены. Сохранены фактически обработанные объекты.".into());
                    Ok(done)
                }
                Err(error) => Err(error.into()),
            }
        });
        self.finish(&ticket, &result, history_failed);
        result.map(|done| done.value)
    }

    fn finish<T>(&self, ticket: &Ticket, result: &Result<Done<T>, Failure>, history_failed: bool) {
        let mut state = match self.lock() {
            Ok(state) => state,
            Err(_) => return,
        };
        let Some(index) = state.active.iter().position(|j| j.op.id == ticket.id) else {
            return;
        };
        let Some(job) = state.active.remove(index) else {
            return;
        };
        self.ready.notify_all();
        state.finishing += 1;
        let mut op = job.op;
        drop(state);
        op.finished_at = Some(now());
        op.can_cancel = false;
        match result {
            Ok(done) => {
                op.result = Some(done.result.clone());
                op.warnings.extend(done.warnings.iter().cloned());
                op.status = if op.warnings.is_empty() && done.result.errors == 0 {
                    Status::Completed
                } else {
                    Status::CompletedWithWarnings
                };
                if op.kind == Kind::PollingChange {
                    op.rollback = RollbackState::Available;
                }
            }
            Err(failure) => {
                op.status = if failure.error.category == Category::Cancelled {
                    Status::Cancelled
                } else {
                    Status::Failed
                };
                op.error = Some(failure.error.clone());
            }
        }
        if history_failed {
            op.warnings
                .push("Не удалось сохранить начало операции в историю.".into());
        }
        update_completion_stage(&mut op);
        match self.history() {
            Ok(history) => match history.put(op.clone(), None) {
                Err(error) => op.warnings.push(format!(
                    "История не сохранила итог операции. {}",
                    error.message
                )),
                Ok(()) => {
                    let saved_warning_count = op.warnings.len();
                    if let Some(config) = history
                        .auto_export()
                        .filter(|config| config.accepts(op.kind))
                    {
                        let (path, error) = match reports::export_automatic(&config, &op) {
                            Ok(path) => (Some(path), None),
                            Err(error) => {
                                op.warnings
                                    .push("Автоматический экспорт не выполнен.".into());
                                (None, Some(error.message))
                            }
                        };
                        if history
                            .record_auto_export(AutoExportResult {
                                at: now(),
                                path,
                                error,
                            })
                            .is_err()
                        {
                            op.warnings.push(
                                "Не удалось сохранить статус автоматического экспорта.".into(),
                            );
                        }
                    }
                    if op.warnings.len() != saved_warning_count {
                        update_completion_stage(&mut op);
                        if let Err(error) = history.put(op.clone(), None) {
                            op.warnings.push(format!(
                                "История не сохранила предупреждения. {}",
                                error.message
                            ));
                        }
                    }
                }
            },
            Err(error) => op.warnings.push(format!(
                "Итог не сохранён в постоянной истории. {}",
                error.message
            )),
        }
        update_completion_stage(&mut op);
        if let Ok(mut state) = self.lock() {
            state.finishing -= 1;
            self.ready.notify_all();
            state.recent.push_back(op);
            while state.recent.len() > RECENT {
                state.recent.pop_front();
            }
        }
        (ticket.notify)();
    }

    pub fn shutdown(&self) {
        let Ok(mut state) = self.lock() else { return };
        state.stopped = true;
        for job in &state.active {
            if job.op.can_cancel {
                job.token.store(true, Ordering::Release);
            }
        }
        self.ready.notify_all();
        let _wait = self
            .ready
            .wait_timeout_while(state, Duration::from_millis(750), |s| {
                !s.active.is_empty() || s.finishing != 0
            });
        // An unfinished durable record is recovered as Interrupted on next launch.
    }
}

fn update_completion_stage(op: &mut Operation) {
    if op.status == Status::Completed && !op.warnings.is_empty() {
        op.status = Status::CompletedWithWarnings;
    }
    op.stage = op.status.label().into();
}

impl Ticket {
    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn request_cancel(&self) -> Result<(), Error> {
        self.core.cancel(&self.id, self.notify.as_ref())
    }
    pub fn token(&self) -> Arc<AtomicBool> {
        self.token.clone()
    }
    pub fn with_deadline(&self, deadline: Instant) -> Self {
        let mut ticket = self.clone();
        ticket.deadline = Some(deadline);
        ticket
    }

    pub fn limit_timeout(&self, timeout: Duration) -> Duration {
        self.deadline.map_or(timeout, |deadline| {
            timeout.min(deadline.saturating_duration_since(Instant::now()))
        })
    }

    pub fn cancelled(&self) -> bool {
        self.token.load(Ordering::Acquire)
    }
    pub fn progress(&self, stage: &str, progress: Option<u8>) {
        let Ok(mut state) = self.core.lock() else {
            return;
        };
        let Some(job) = state.active.iter_mut().find(|j| j.op.id == self.id) else {
            return;
        };
        if job.op.status != Status::Running
            || (job.op.stage == stage && job.op.progress == progress)
        {
            return;
        }
        job.op.stage = stage.into();
        job.op.progress = progress.map(|value| value.min(100));
        let timestamp = Instant::now();
        if job
            .notification_at
            .is_none_or(|at| timestamp.duration_since(at) >= Duration::from_millis(300))
        {
            job.notification_at = Some(timestamp);
            drop(state);
            (self.notify)();
        }
    }
    pub fn freeze(&self, stage: &str) -> Result<(), Error> {
        let mut state = self.core.lock()?;
        let job = state
            .active
            .iter_mut()
            .find(|j| j.op.id == self.id)
            .ok_or_else(missing)?;
        if self.cancelled() {
            return Err(Error::cancelled(&job.op.module));
        }
        if !job.op.can_cancel {
            return Ok(());
        }
        job.op.can_cancel = false;
        job.op.stage = stage.into();
        drop(state);
        (self.notify)();
        Ok(())
    }
    pub fn backup(&self, undo: Undo) -> Result<(), Error> {
        let op = self
            .core
            .lock()?
            .active
            .iter()
            .find(|j| j.op.id == self.id)
            .map(|j| j.op.clone())
            .ok_or_else(missing)?;
        self.core.history()?.put(op, Some(undo))
    }
}
