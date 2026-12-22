mod diagnostic_engine;
mod dns_benchmark;
mod dns_lookup;
mod ip_profile;
mod latency_monitor;
mod network_diagnostics;
mod statistics;
mod tls_inspector;

use crate::aurora_core::{
    self, CoreState,
    contracts::{Category, Error, Kind, Outcome, ReportFormat, now},
    operations::{Done, Ticket},
    reports,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::VecDeque,
    future::Future,
    path::PathBuf,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tauri::{AppHandle, State};

const SOURCE: &str = "network";

fn error(code: &str, category: Category, message: &str) -> Error {
    Error::new(code, category, SOURCE, message)
}
fn invalid(message: &str) -> Error {
    Error::invalid(SOURCE, message)
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub(crate) enum Request {
    Local,
    Benchmark {
        config: dns_benchmark::Config,
    },
    Diagnostics {
        config: network_diagnostics::Config,
    },
    Latency {
        config: latency_monitor::Config,
    },
    PublicIp {
        address: String,
        current: bool,
    },
    Dns {
        name: String,
        record_type: dns_lookup::RecordType,
        resolver: dns_lookup::Resolver,
    },
    Tls {
        target: String,
    },
}

#[derive(Serialize)]
pub(crate) struct Response {
    id: String,
    obtained_at: u64,
    elapsed_ms: u64,
    rows: Vec<Row>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    benchmark: Vec<dns_benchmark::BenchRow>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    steps: Vec<network_diagnostics::Step>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    findings: Vec<diagnostic_engine::Finding>,
    #[serde(skip_serializing_if = "Option::is_none")]
    quality_status: Option<diagnostic_engine::Status>,
    #[serde(skip_serializing_if = "Option::is_none")]
    latency: Option<latency_monitor::Latency>,
}

#[derive(Serialize)]
struct Row {
    section: String,
    field: String,
    value: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    ttl: Option<u32>,
}

#[derive(Default)]
pub(crate) struct Output {
    rows: Vec<Row>,
    warnings: Vec<String>,
    benchmark: Vec<dns_benchmark::BenchRow>,
    steps: Vec<network_diagnostics::Step>,
    findings: Vec<diagnostic_engine::Finding>,
    quality_status: Option<diagnostic_engine::Status>,
    latency: Option<latency_monitor::Latency>,
    tls_verified: Option<bool>,
}

impl Output {
    pub(crate) fn row(&mut self, section: &str, field: impl Into<String>, value: impl ToString) {
        self.rows.push(Row {
            section: section.into(),
            field: field.into(),
            value: value.to_string(),
            ttl: None,
        });
    }
}

pub(crate) struct DiagnosticSignal {
    pub title: &'static str,
    pub status: &'static str,
    pub evidence: String,
    pub limits: &'static str,
    pub action: &'static str,
}

pub(crate) fn diagnostic_signals(
    ticket: &Ticket,
    external: bool,
) -> Result<Vec<DiagnosticSignal>, Error> {
    use diagnostic_engine::Status;
    use network_diagnostics::Stage;
    let stages = if external {
        vec![Stage::Tcp, Stage::Dns, Stage::Tls]
    } else {
        vec![Stage::Local]
    };
    let output = tauri::async_runtime::block_on(bounded(
        ticket,
        if external { 25 } else { 4 },
        network_diagnostics::run(
            network_diagnostics::Config {
                stages,
                compare_cloudflare: false,
            },
            ticket,
        ),
    ))?;
    let level = |s| match s {
        Status::Healthy => "healthy",
        Status::Warning => "warning",
        Status::Critical => "critical",
        Status::Unavailable => "unavailable",
        Status::Inconclusive => "inconclusive",
        Status::NotTested => "not_tested",
    };
    let mut rows: Vec<_> = output
        .findings
        .into_iter()
        .map(|f| DiagnosticSignal {
            title: f.title,
            status: level(f.status),
            evidence: f.evidence,
            limits: f.alternatives,
            action: f.action,
        })
        .collect();
    for step in output
        .steps
        .into_iter()
        .filter(|s| s.status != Status::NotTested)
    {
        rows.push(DiagnosticSignal {
            title: step.title,
            status: level(step.status),
            evidence: if external {
                format!("Этап занял {} мс.", step.elapsed_ms)
            } else {
                step.detail
            },
            limits: "Наблюдение относится к указанному этапу и выбранным целям.",
            action: "Откройте Network Diagnostics для просмотра локальных подробностей.",
        });
    }
    Ok(rows)
}

#[derive(Default)]
pub(crate) struct NetworkResults(Mutex<VecDeque<Arc<Response>>>);

fn check_cancelled(ticket: &Ticket) -> Result<(), Error> {
    if ticket.cancelled() {
        Err(Error::cancelled(SOURCE))
    } else {
        Ok(())
    }
}

async fn bounded<T>(
    ticket: &Ticket,
    seconds: u64,
    operation: impl Future<Output = Result<T, Error>>,
) -> Result<T, Error> {
    let cancel = async {
        let mut tick = tokio::time::interval(Duration::from_millis(40));
        loop {
            tick.tick().await;
            if ticket.cancelled() {
                break;
            }
        }
    };
    tokio::select! {
        biased;
        () = cancel => Err(Error::cancelled(SOURCE)),
        value = tokio::time::timeout(Duration::from_secs(seconds), operation) =>
            value.map_err(|_| error("network_timeout", Category::Timeout, "Истекло время ожидания сетевого ответа."))?,
    }
}

#[tauri::command]
pub(crate) async fn network_inspect(
    app: AppHandle,
    core: State<'_, CoreState>,
    state: State<'_, Arc<NetworkResults>>,
    request: Request,
) -> Result<Arc<Response>, Error> {
    let kind = match &request {
        Request::Local => Kind::NetworkInterfaces,
        Request::Benchmark { .. } => Kind::NetworkBenchmark,
        Request::Diagnostics { .. } => Kind::NetworkDiagnostics,
        Request::Latency { .. } => Kind::NetworkLatency,
        Request::PublicIp { .. } => Kind::NetworkIp,
        Request::Dns { .. } => Kind::NetworkDns,
        Request::Tls { .. } => Kind::NetworkTls,
    };
    let state = Arc::clone(state.inner());
    aurora_core::run(app, Arc::clone(&core.0), kind, true, move |ticket| {
        let start = Instant::now();
        ticket.progress("Получение данных", None);
        let result = match request {
            Request::Local => crate::net_monitor::local_network_profile(),
            Request::Benchmark { config } => tauri::async_runtime::block_on(bounded(
                ticket,
                110,
                dns_benchmark::run(config, ticket),
            )),
            Request::Diagnostics { config } => tauri::async_runtime::block_on(bounded(
                ticket,
                26,
                network_diagnostics::run(config, ticket),
            )),
            Request::Latency { config } => tauri::async_runtime::block_on(bounded(
                ticket,
                36,
                latency_monitor::run(config, ticket),
            )),
            Request::PublicIp { address, current } => tauri::async_runtime::block_on(bounded(
                ticket,
                12,
                ip_profile::lookup(&address, current),
            )),
            Request::Dns {
                name,
                record_type,
                resolver,
            } => tauri::async_runtime::block_on(bounded(
                ticket,
                12,
                dns_lookup::lookup(&name, record_type, resolver),
            )),
            Request::Tls { target } => {
                tauri::async_runtime::block_on(bounded(ticket, 12, tls_inspector::inspect(&target)))
            }
        }?;
        ticket.freeze("Получен результат")?;
        let response = Arc::new(Response {
            id: ticket.id().into(),
            obtained_at: now(),
            elapsed_ms: start.elapsed().as_millis() as u64,
            rows: result.rows,
            benchmark: result.benchmark,
            steps: result.steps,
            findings: result.findings,
            quality_status: result.quality_status,
            latency: result.latency,
        });
        let mut results = state.0.lock().map_err(|_| cache_error())?;
        results.push_front(Arc::clone(&response));
        results.truncate(8);
        Ok(Done {
            result: Outcome::counts(
                "Сетевая проверка завершена.",
                response.processed(),
                result.warnings.len() as u64,
                None,
            ),
            warnings: result.warnings,
            value: response,
        })
    })
    .await
    .map_err(|failure| failure.error)
}

fn cache_error() -> Error {
    error(
        "network_cache",
        Category::InternalError,
        "Не удалось прочитать результаты проверки.",
    )
}

#[tauri::command]
pub(crate) async fn network_export(
    app: AppHandle,
    core: State<'_, CoreState>,
    state: State<'_, Arc<NetworkResults>>,
    id: String,
    directory: PathBuf,
    format: Option<ReportFormat>,
) -> Result<PathBuf, Error> {
    aurora_core::operations::validate_id(&id)?;
    let response = state
        .0
        .lock()
        .map_err(|_| cache_error())?
        .iter()
        .find(|entry| entry.id == id)
        .cloned()
        .ok_or_else(|| {
            error(
                "network_result_expired",
                Category::NotFound,
                "Результат вышел из кеша. Повторите проверку.",
            )
        })?;
    aurora_core::run(
        app,
        Arc::clone(&core.0),
        Kind::NetworkExport,
        true,
        move |ticket| {
            let rows = response.report_rows()?;
            let path = reports::export_details(
                &directory,
                "network-inspection",
                ticket,
                format.unwrap_or(ReportFormat::Csv),
                &*response,
                &["Раздел", "Поле", "Значение", "TTL, с", "Получено (Unix мс)"],
                &rows,
            )?;
            Ok(Done::new(
                path,
                Outcome::counts("Локальный сетевой отчёт сохранён.", 1, 0, None),
            ))
        },
    )
    .await
    .map_err(|failure| failure.error)
}

impl Response {
    fn processed(&self) -> u64 {
        if !self.benchmark.is_empty() {
            return self.benchmark.iter().map(|row| row.total as u64).sum();
        }
        if !self.steps.is_empty() {
            return self
                .steps
                .iter()
                .filter(|step| step.status != diagnostic_engine::Status::NotTested)
                .count() as u64;
        }
        self.latency
            .as_ref()
            .map_or(self.rows.len() as u64, |series| series.points.len() as u64)
    }

    fn report_rows(&self) -> Result<Vec<Vec<String>>, Error> {
        let mut rows = Vec::new();
        let when = self.obtained_at.to_string();
        let mut add = |section: &str, name: &str, value: String, ttl: Option<u32>| {
            rows.push(vec![
                section.into(),
                name.into(),
                value,
                ttl.map(|n| n.to_string()).unwrap_or_default(),
                when.clone(),
            ]);
        };
        add(
            "Отчёт",
            "Длительность, мс",
            self.elapsed_ms.to_string(),
            None,
        );
        if let Some(status) = self.quality_status {
            add("Отчёт", "Сводный статус", format!("{status:?}"), None);
        }
        for row in &self.rows {
            add(&row.section, &row.field, row.value.clone(), row.ttl);
        }
        for benchmark in &self.benchmark {
            let section = benchmark.endpoint.as_ref().map_or_else(
                || benchmark.label.clone(),
                |address| format!("{} · {address}", benchmark.label),
            );
            add(&section, "Транспорт", benchmark.protocol.clone(), None);
            for (name, value) in [
                ("Попыток", benchmark.total),
                ("Ответов", benchmark.successful),
                ("Ошибок", benchmark.errors),
                ("Таймаутов", benchmark.timeouts),
            ] {
                add(&section, name, value.to_string(), None);
            }
            add(
                &section,
                "Доля успеха, %",
                format!("{:.1}", benchmark.success_pct),
                None,
            );
            for (name, value) in [
                ("Все запросы", benchmark.stats),
                ("Первый проход", benchmark.first),
                ("Повторы", benchmark.repeated),
            ] {
                for (metric, number) in stats_fields(value) {
                    add(&section, &format!("{name} · {metric}, мс"), number, None);
                }
            }
            for (code, count) in &benchmark.failures {
                add(&section, code, count.to_string(), None);
            }
            for recommendation in &benchmark.recommendation {
                add(&section, "Рекомендация", (*recommendation).into(), None);
            }
        }
        for step in &self.steps {
            add(step.title, "Статус", format!("{:?}", step.status), None);
            add(
                step.title,
                "Длительность, мс",
                step.elapsed_ms.to_string(),
                None,
            );
            add(step.title, "Результат", step.detail.clone(), None);
        }
        for finding in &self.findings {
            for (field, value) in [
                ("Статус", format!("{:?}", finding.status)),
                ("Достоверность", finding.confidence.into()),
                ("Измерения", finding.evidence.clone()),
                ("Альтернативы", finding.alternatives.into()),
                ("Действие", finding.action.into()),
                ("Ограничения", finding.limit.into()),
            ] {
                add(finding.title, field, value, None);
            }
        }
        if let Some(latency) = &self.latency {
            add("Задержка", "Цель", latency.target.clone(), None);
            add("Задержка", "Метод", format!("{:?}", latency.method), None);
            add(
                "Задержка",
                "Ответов",
                format!("{}/{}", latency.responses, latency.points.len()),
                None,
            );
            add("Задержка", "Таймаутов", latency.timeouts.to_string(), None);
            add(
                "Задержка",
                "Доля ответов, %",
                format!("{:.1}", latency.response_pct),
                None,
            );
            for (field, value) in stats_fields(latency.stats) {
                add("Задержка", &format!("{field}, мс"), value, None);
            }
            for point in &latency.points {
                add(
                    "Сессия задержки",
                    &point.time_ms.to_string(),
                    point
                        .elapsed_ms
                        .map_or_else(|| point.outcome.into(), |ms| format!("{ms:.2} мс")),
                    None,
                );
            }
        }
        Ok(rows)
    }
}

fn stats_fields(stats: statistics::Stats) -> [(&'static str, String); 6] {
    [
        ("Минимум", stats.min),
        ("Среднее", stats.mean),
        ("Медиана", stats.median),
        ("P95", stats.p95),
        ("Максимум", stats.max),
        ("Разброс", stats.spread),
    ]
    .map(|(label, number)| {
        (
            label,
            number.map_or_else(|| "Н/Д".into(), |v| format!("{v:.2}")),
        )
    })
}
