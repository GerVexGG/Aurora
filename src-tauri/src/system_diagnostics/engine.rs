use super::{
    Diagnostics, adapters,
    check_registry::{self, Check, Descriptor, Mode},
    contracts::{Availability, Timing},
    events::Group,
    rules::{self, Finding, Status},
    snapshots::{self, Change, Store, Summary},
};
use crate::{
    AppState,
    aurora_core::{
        self, CoreState,
        contracts::{Category, Error, Kind, Outcome, ReportFormat, now},
        operations::{Done, Ticket, validate_id},
        reports,
    },
};
use serde::{Deserialize, Serialize};
use std::{
    path::PathBuf,
    sync::{Arc, Mutex, atomic::AtomicBool},
    time::{Duration, Instant},
};
use tauri::{AppHandle, Manager, State};

pub(super) const SCHEMA: u32 = 1;
const SOURCE: &str = "diagnostics";

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Execution {
    Completed,
    Partial,
    Unavailable,
    TimedOut,
    Failed,
    Cancelled,
    NotRun,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub(super) struct EventBatch {
    pub groups: Vec<Group>,
    pub unavailable_channels: usize,
    pub capped_channels: usize,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub(crate) struct ResultData {
    pub(super) findings: Vec<Finding>,
    pub(super) events: Option<EventBatch>,
    pub(super) execution: Execution,
}

impl ResultData {
    pub fn new(findings: Vec<Finding>, partial: bool) -> Self {
        let execution = if findings.iter().all(|r| r.status == Status::Unavailable) {
            Execution::Unavailable
        } else if partial {
            Execution::Partial
        } else {
            Execution::Completed
        };
        Self {
            findings,
            events: None,
            execution,
        }
    }

    pub(super) fn provider_unavailable(check: Check, timing: Timing, at: u64, note: &str) -> Self {
        let mut value = Self::new(
            vec![rules::unknown(
                check,
                "provider",
                at,
                note,
                "Повторите выбранную проверку при необходимости.",
            )],
            true,
        );
        value.execution = match timing.status {
            Availability::Timeout => Execution::TimedOut,
            Availability::InitializationFailed => Execution::Failed,
            _ => Execution::Unavailable,
        };
        value
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub(crate) struct ResultRow {
    pub id: Check,
    pub rule: u32,
    pub elapsed_ms: u64,
    pub route: String,
    pub data: ResultData,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub(crate) struct Scan {
    pub schema: u32,
    pub id: String,
    pub app_version: String,
    pub rules_version: u32,
    pub mode: Mode,
    pub started_at: u64,
    pub elapsed_ms: u64,
    pub cancelled: bool,
    pub checks: Vec<ResultRow>,
}

impl Scan {
    fn new(id: &str, mode: Mode) -> Self {
        Self {
            schema: SCHEMA,
            id: id.into(),
            app_version: env!("CARGO_PKG_VERSION").into(),
            rules_version: 2,
            mode,
            started_at: now(),
            elapsed_ms: 0,
            cancelled: false,
            checks: Vec::new(),
        }
    }
    pub fn attempted(&self) -> usize {
        self.checks
            .iter()
            .filter(|check| check.data.execution != Execution::NotRun)
            .count()
    }

    pub fn incomplete(&self) -> usize {
        self.checks
            .iter()
            .filter(|c| c.data.execution != Execution::Completed)
            .count()
    }
}

#[derive(Default)]
pub(crate) struct Engine {
    latest: Mutex<Option<Scan>>,
    store: Store,
}

fn internal() -> Error {
    Error::new(
        "diagnostic_state",
        Category::InternalError,
        SOURCE,
        "Состояние диагностики недоступно.",
    )
}
fn invalid(text: &str) -> Error {
    Error::invalid(SOURCE, text)
}

fn execute(
    scan: &mut Scan,
    plan: Vec<Check>,
    ticket: &Ticket,
    mut read: impl FnMut(Check, &Ticket) -> Result<ResultData, Error>,
) {
    let started = Instant::now();
    let count = plan.len().max(1);
    for (index, id) in plan.into_iter().enumerate() {
        let d = id.descriptor();
        let begin = Instant::now();
        let data = if ticket.cancelled() {
            ResultData {
                findings: vec![],
                events: None,
                execution: Execution::NotRun,
            }
        } else {
            ticket.progress(d.title, Some((index * 100 / count) as u8));
            match read(id, ticket) {
                Ok(mut data) => {
                    if ticket.cancelled() {
                        data.execution = Execution::Cancelled;
                    }
                    data
                }
                Err(error) => {
                    let execution = match error.category {
                        Category::Cancelled => Execution::Cancelled,
                        Category::Timeout => Execution::TimedOut,
                        Category::AccessDenied
                        | Category::Unsupported
                        | Category::DependencyUnavailable
                        | Category::NotFound => Execution::Unavailable,
                        _ => Execution::Failed,
                    };
                    let mut value = ResultData::new(
                        vec![rules::unknown(
                            id,
                            "request",
                            now(),
                            match execution {
                                Execution::Cancelled => "Проверка отменена.",
                                Execution::TimedOut => "Источник не ответил в отведённое время.",
                                Execution::Unavailable => {
                                    "Источник отказал в доступе или недоступен."
                                }
                                _ => "Ошибка чтения источника.",
                            },
                            "Проверьте подробности соответствующего модуля.",
                        )],
                        true,
                    );
                    value.execution = execution;
                    value
                }
            }
        };
        scan.checks.push(ResultRow {
            id,
            rule: d.rule_version,
            route: id.route().into(),
            elapsed_ms: begin.elapsed().as_millis() as u64,
            data,
        });
    }
    scan.elapsed_ms = started.elapsed().as_millis() as u64;
    scan.cancelled = ticket.cancelled();
}

fn run_provider<T: Send + 'static>(
    id: Check,
    budget: Duration,
    ticket: &Ticket,
    read: impl FnOnce(Ticket) -> T + Send + 'static,
) -> Result<(Option<T>, Timing), Error> {
    static ACTIVE: [AtomicBool; check_registry::REGISTRY.len()] =
        [const { AtomicBool::new(false) }; check_registry::REGISTRY.len()];
    let provider_ticket = ticket.with_deadline(Instant::now() + budget);
    super::bounded_query(
        &ACTIVE[id as usize],
        id.descriptor().source,
        budget,
        ticket,
        move || read(provider_ticket),
    )
}

#[tauri::command]
pub(crate) fn unified_registry() -> &'static [Descriptor] {
    check_registry::REGISTRY
}

#[tauri::command]
pub(crate) async fn unified_scan(
    app: AppHandle,
    core: State<'_, CoreState>,
    state: State<'_, Arc<Engine>>,
    mode: Mode,
    selected: Vec<Check>,
    external: bool,
) -> Result<(), Error> {
    let plan = check_registry::plan(mode, &selected, external)
        .ok_or_else(|| invalid("Проверьте состав и разрешение внешней диагностики."))?;
    let engine = Arc::clone(state.inner());
    let owner = app.clone();
    let coordinator = core.0.clone();
    aurora_core::run(
        app,
        core.0.clone(),
        Kind::UnifiedDiagnostics,
        true,
        move |ticket| {
            let mut scan = Scan::new(ticket.id(), mode);
            let mut base = None;
            execute(&mut scan, plan, ticket, |id, ticket| {
                let owner = owner.clone();
                let core = coordinator.clone();
                let cached = base.clone();
                let d = id.descriptor();
                let budget = Duration::from_secs(d.timeout_secs);
                let (read, timing) = run_provider(id, budget, ticket, move |ticket| {
                    let app_state = owner.state::<AppState>();
                    let hw = owner.state::<Arc<Diagnostics>>();
                    let mut ctx = adapters::Context {
                        app: &owner,
                        state: &app_state,
                        hardware: &hw,
                        core: &core,
                        base: cached,
                        mode,
                    };
                    adapters::collect(&mut ctx, id, &ticket).map(|result| (result, ctx.base))
                })?;
                match read {
                    Some(result) => result.map(|(data, inventory)| {
                        base = inventory;
                        data
                    }),
                    None => Ok(ResultData::provider_unavailable(
                        id,
                        timing,
                        now(),
                        timing.status.label(),
                    )),
                }
            });
            match ticket.freeze("Публикация диагностики") {
                Ok(()) => (),
                Err(_) if ticket.cancelled() => scan.cancelled = true,
                Err(error) => return Err(error.into()),
            }
            let misses = scan.incomplete();
            let count = scan.checks.len();
            let cancelled = scan.cancelled;
            *engine.latest.lock().map_err(|_| internal())? = Some(scan);
            if cancelled {
                return Err(Error::cancelled(SOURCE).into());
            }
            let mut result = Done::new(
                (),
                Outcome::counts(
                    "Комплексная диагностика завершена.",
                    (count - misses) as u64,
                    misses as u64,
                    None,
                ),
            );
            if misses > 0 {
                result
                    .warnings
                    .push("Часть проверок имеет ограничения покрытия.".into());
            }
            Ok(result)
        },
    )
    .await
    .map_err(|f| f.error)
}

#[tauri::command]
pub(crate) fn unified_latest(state: State<'_, Arc<Engine>>) -> Result<Option<Scan>, Error> {
    Ok(state.latest.lock().map_err(|_| internal())?.clone())
}

#[tauri::command]
pub(crate) async fn unified_snapshot_list(
    state: State<'_, Arc<Engine>>,
) -> Result<snapshots::Listing, Error> {
    let engine = state.inner().clone();
    aurora_core::background(move || engine.store.list()).await
}

#[tauri::command]
pub(crate) async fn unified_snapshot_get(
    state: State<'_, Arc<Engine>>,
    id: String,
) -> Result<Scan, Error> {
    validate_id(&id)?;
    let engine = state.inner().clone();
    aurora_core::background(move || engine.store.get(&id)).await
}

#[tauri::command]
pub(crate) async fn unified_snapshot_save(
    state: State<'_, Arc<Engine>>,
    id: String,
) -> Result<Summary, Error> {
    validate_id(&id)?;
    let engine = state.inner().clone();
    aurora_core::background(move || {
        let scan = engine
            .latest
            .lock()
            .map_err(|_| internal())?
            .as_ref()
            .filter(|s| s.id == id)
            .cloned()
            .ok_or_else(|| invalid("Выберите последнюю проверку для сохранения."))?;
        engine.store.save(scan)
    })
    .await
}

#[tauri::command]
pub(crate) async fn unified_snapshot_delete(
    state: State<'_, Arc<Engine>>,
    id: String,
    confirmed: bool,
) -> Result<(), Error> {
    validate_id(&id)?;
    if !confirmed {
        return Err(invalid("Подтвердите удаление выбранного снимка."));
    }
    let engine = state.inner().clone();
    aurora_core::background(move || engine.store.remove(&id)).await
}

#[tauri::command]
pub(crate) async fn unified_snapshot_retention(
    state: State<'_, Arc<Engine>>,
    days: u16,
) -> Result<(), Error> {
    let engine = state.inner().clone();
    aurora_core::background(move || engine.store.retention(days)).await
}

#[tauri::command]
pub(crate) async fn unified_compare(
    state: State<'_, Arc<Engine>>,
    before: String,
    after: String,
) -> Result<Vec<Change>, Error> {
    validate_id(&before)?;
    validate_id(&after)?;
    if before == after {
        return Err(invalid("Выберите два разных снимка."));
    }
    let engine = state.inner().clone();
    aurora_core::background(move || engine.store.compare(&before, &after)).await
}

#[tauri::command]
pub(crate) async fn unified_preset(
    state: State<'_, Arc<Engine>>,
    selected: Option<Vec<Check>>,
) -> Result<Vec<Check>, Error> {
    if selected
        .as_ref()
        .is_some_and(|v| v.len() > check_registry::REGISTRY.len())
    {
        return Err(invalid("Набор проверок превышает допустимый размер."));
    }
    let engine = state.inner().clone();
    aurora_core::background(move || engine.store.preset(selected)).await
}

const REPORT_COLUMNS: &[&str] = &[
    "Категория",
    "Проверка",
    "Находка",
    "Выполнение",
    "Статус",
    "Доказательства",
    "Источник",
    "Время",
    "Достоверность",
    "Ограничения",
    "Рекомендация",
];

fn report_rows(scan: &Scan) -> Vec<Vec<String>> {
    let mut out = vec![vec![
        "Режим и время".into(),
        format!("{:?}", scan.mode),
        String::new(),
        String::new(),
        String::new(),
        format!(
            "{} мс, версия правил {}, начато {}/{}, с полным покрытием {}, отменена {}",
            scan.elapsed_ms,
            scan.rules_version,
            scan.attempted(),
            scan.checks.len(),
            scan.checks.len() - scan.incomplete(),
            scan.cancelled
        ),
        String::new(),
        scan.started_at.to_string(),
        String::new(),
        String::new(),
        String::new(),
    ]];
    for item in &scan.checks {
        let d = item.id.descriptor();
        let run = format!("{:?}", item.data.execution);
        for finding in &item.data.findings {
            out.push(vec![
                d.category.into(),
                d.title.into(),
                finding.title.clone(),
                run.clone(),
                format!("{:?}", finding.status),
                finding.evidence.clone(),
                finding.source.clone(),
                if finding.at == 0 {
                    String::new()
                } else {
                    finding.at.to_string()
                },
                finding.confidence.clone(),
                format!("{} {}", finding.explanation, finding.limits),
                finding.action.clone(),
            ]);
        }
        if item.data.findings.is_empty() {
            out.push(vec![
                d.category.into(),
                d.title.into(),
                String::new(),
                run,
                String::new(),
                String::new(),
                d.source.into(),
                String::new(),
                String::new(),
                String::new(),
                String::new(),
            ]);
        }
        if let Some(events) = &item.data.events {
            for group in &events.groups {
                out.push(vec![
                    d.category.into(),
                    d.title.into(),
                    format!("Event ID {}", group.id),
                    "Event Log".into(),
                    format!("Уровень {}", group.level),
                    format!(
                        "Event ID {} · {} событий · первое {}",
                        group.id, group.count, group.first
                    ),
                    group.provider.clone(),
                    group.last.clone(),
                    String::new(),
                    group.meaning.clone(),
                    String::new(),
                ]);
            }
        }
    }
    out
}

#[tauri::command]
pub(crate) async fn unified_export(
    app: AppHandle,
    core: State<'_, CoreState>,
    state: State<'_, Arc<Engine>>,
    id: String,
    directory: PathBuf,
    format: ReportFormat,
) -> Result<PathBuf, Error> {
    validate_id(&id)?;
    let engine = state.inner().clone();
    aurora_core::run(
        app,
        core.0.clone(),
        Kind::UnifiedReport,
        true,
        move |ticket| {
            let start = Instant::now();
            let cached = engine
                .latest
                .lock()
                .map_err(|_| internal())?
                .as_ref()
                .filter(|s| s.id == id)
                .cloned();
            let scan = match cached {
                Some(s) => s,
                None => engine.store.get(&id)?,
            };
            ticket.progress("Формирование сводного отчёта", None);
            let rows = report_rows(&scan);
            let path = reports::export_details(
                &directory,
                "system-diagnostics",
                ticket,
                format,
                &scan,
                REPORT_COLUMNS,
                &rows,
            )?;
            Ok(Done::new(
                path,
                Outcome::counts(
                    &format!("Отчёт сохранён за {} мс.", start.elapsed().as_millis()),
                    rows.len() as u64,
                    0,
                    None,
                ),
            ))
        },
    )
    .await
    .map_err(|f| f.error)
}

#[cfg(test)]
#[path = "engine_tests.rs"]
mod engine_tests;

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn provider_deadline_returns_without_waiting_for_a_blocked_provider() {
        let core = Arc::new(crate::aurora_core::operations::Core::new(None));
        let result = core.run(Kind::UnifiedDiagnostics, true, Arc::new(|| {}), |ticket| {
            let (release, blocked) = std::sync::mpsc::channel::<()>();
            let (value, timing) =
                run_provider(Check::Load, Duration::from_millis(25), ticket, move |_| {
                    let _ = blocked.recv();
                    42
                })?;
            assert_eq!(timing.status, Availability::Timeout);
            assert_eq!(value, None);
            drop(release);
            Ok(Done::new((), Outcome::counts("fixture", 1, 0, None)))
        });
        assert!(result.is_ok());
    }

    #[test]
    fn execution_continues_past_timeout_and_retains_partial_after_cancel() {
        use crate::aurora_core::operations::Core;
        let core = Arc::new(Core::new(None));
        let check = core.run(Kind::UnifiedDiagnostics, true, Arc::new(|| {}), |ticket| {
            let mut scan = Scan::new(ticket.id(), Mode::Custom);
            execute(
                &mut scan,
                vec![Check::Cpu, Check::Memory, Check::Firmware, Check::Network],
                ticket,
                |id, _| match id {
                    Check::Cpu => Err(Error::new("fixture", Category::Timeout, SOURCE, "Fixture")),
                    Check::Memory => Ok(ResultData::new(
                        vec![rules::finding(
                            id,
                            "fixture",
                            Status::Healthy,
                            "Fixture",
                            "42",
                            now(),
                            ("", "", ""),
                        )],
                        false,
                    )),
                    Check::Firmware => {
                        core.cancel(ticket.id(), &|| {}).unwrap();
                        Err(Error::cancelled(SOURCE))
                    }
                    _ => panic!("cancelled check executed"),
                },
            );
            assert_eq!(scan.checks[0].data.execution, Execution::TimedOut);
            assert_eq!(scan.checks[1].data.execution, Execution::Completed);
            assert_eq!(scan.checks[2].data.execution, Execution::Cancelled);
            assert_eq!(scan.checks[3].data.execution, Execution::NotRun);
            assert!(scan.cancelled);
            eprintln!("fixture_cancelled_scan_ms={}", scan.elapsed_ms);
            Err::<Done<()>, _>(Error::cancelled(SOURCE).into())
        });
        assert!(check.is_err());
    }
}
