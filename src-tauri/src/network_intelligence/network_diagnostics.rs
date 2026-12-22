use super::{
    Output, check_cancelled,
    diagnostic_engine::{self, Evidence, Status},
    dns_benchmark,
    dns_lookup::{RecordType, Resolver},
    error, invalid,
    latency_monitor::{self, Method},
    tls_inspector,
};
use crate::{
    aurora_core::{
        contracts::{Category, Error},
        operations::Ticket,
    },
    net_monitor::{LocalFacts, NetworkMonitorState, NetworkTelemetrySnapshot},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeSet,
    net::SocketAddr,
    time::{Duration, Instant},
};

#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Stage {
    Local,
    Gateway,
    Tcp,
    Dns,
    Tls,
    Traffic,
}
const PLAN: [Stage; 6] = [
    Stage::Local,
    Stage::Gateway,
    Stage::Tcp,
    Stage::Dns,
    Stage::Tls,
    Stage::Traffic,
];

impl Stage {
    fn title(self) -> &'static str {
        match self {
            Self::Local => "Интерфейсы и маршруты",
            Self::Gateway => "Шлюз",
            Self::Tcp => "Внешний TCP",
            Self::Dns => "DNS-разрешение",
            Self::Tls => "Доверенное TLS",
            Self::Traffic => "Фоновый трафик",
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct Config {
    pub(super) stages: Vec<Stage>,
    pub(super) compare_cloudflare: bool,
}

#[derive(Serialize)]
pub(super) struct Step {
    pub(super) title: &'static str,
    pub(super) status: Status,
    pub(super) elapsed_ms: u64,
    pub(super) detail: String,
}

async fn local() -> Result<(Output, LocalFacts), Error> {
    tokio::task::spawn_blocking(crate::net_monitor::local_network_context)
        .await
        .map_err(|_| {
            error(
                "diagnostic_worker",
                Category::InternalError,
                "Не удалось прочитать локальное состояние сети.",
            )
        })?
}

async fn telemetry(
    state: NetworkMonitorState,
) -> (NetworkMonitorState, Option<NetworkTelemetrySnapshot>) {
    tokio::task::spawn_blocking(move || {
        let mut state = state;
        let data = state.snapshot(None, false).ok();
        (state, data)
    })
    .await
    .unwrap_or_else(|_| (NetworkMonitorState::new(), None))
}

fn traffic_rows(out: &mut Output, samples: &[NetworkTelemetrySnapshot]) {
    let section = Stage::Traffic.title();
    let rates = &samples[1..];
    if let Some(last) = rates.last() {
        out.row(
            section,
            "Текущие RX / TX, Б/с",
            format!(
                "{:.0} / {:.0}",
                last.total_rx_bytes_per_sec, last.total_tx_bytes_per_sec
            ),
        );
    }
    let elapsed = samples
        .last()
        .zip(samples.first())
        .map_or(0, |(last, first)| {
            last.timestamp_ms.saturating_sub(first.timestamp_ms)
        });
    for (name, rate) in [
        (
            "RX",
            (|snap: &NetworkTelemetrySnapshot| snap.total_rx_bytes_per_sec)
                as fn(&NetworkTelemetrySnapshot) -> f64,
        ),
        (
            "TX",
            (|snap: &NetworkTelemetrySnapshot| snap.total_tx_bytes_per_sec)
                as fn(&NetworkTelemetrySnapshot) -> f64,
        ),
    ] {
        let mut weighted = 0.0;
        let mut peak: f64 = 0.0;
        for pair in samples.windows(2) {
            weighted +=
                rate(&pair[1]) * pair[1].timestamp_ms.saturating_sub(pair[0].timestamp_ms) as f64;
            peak = peak.max(rate(&pair[1]));
        }
        if elapsed > 0 {
            out.row(
                section,
                format!("{name} · среднее / пик, Б/с"),
                format!("{:.0} / {:.0}", weighted / elapsed as f64, peak),
            );
        }
    }
    out.row(
        section,
        "Период наблюдения",
        format!("{elapsed} мс, {} интервалов", rates.len()),
    );
    out.row(section,"Активность процессов","Атрибуция байтов отдельному процессу недоступна. Список сокетов не показывает объём трафика процесса.");
}

fn status_for(ok: usize, total: usize) -> Status {
    if total == 0 {
        Status::NotTested
    } else if ok == 0 {
        Status::Unavailable
    } else if ok == total {
        Status::Healthy
    } else {
        Status::Warning
    }
}

pub(super) async fn run(config: Config, ticket: &Ticket) -> Result<Output, Error> {
    if config.stages.is_empty() || config.stages.len() > PLAN.len() {
        return Err(invalid("Выберите этапы диагностики."));
    }
    let selected: BTreeSet<_> = config.stages.into_iter().collect();
    let started = Instant::now();
    let mut out = Output::default();
    let mut evidence = Evidence::default();
    let mut samples = Vec::new();
    let mut monitor = NetworkMonitorState::new();
    if selected.contains(&Stage::Traffic) {
        let snapshot;
        (monitor, snapshot) = telemetry(monitor).await;
        samples.extend(snapshot);
    }
    let initial = if selected.contains(&Stage::Local)
        || selected.contains(&Stage::Gateway)
        || selected.contains(&Stage::Traffic)
        || selected.contains(&Stage::Tcp)
    {
        Some(local().await)
    } else {
        None
    };
    let facts = initial
        .as_ref()
        .and_then(|value| value.as_ref().ok())
        .map(|(_, facts)| facts);
    let mut stages_done = 0;
    for stage in PLAN {
        let start = if stage == Stage::Local {
            started
        } else {
            Instant::now()
        };
        if !selected.contains(&stage) {
            out.steps.push(Step {
                title: stage.title(),
                status: Status::NotTested,
                elapsed_ms: 0,
                detail: "Проверка не запускалась.".into(),
            });
            continue;
        }
        check_cancelled(ticket)?;
        ticket.progress(
            stage.title(),
            Some((stages_done * 100 / selected.len()) as u8),
        );
        let (status, detail) = match stage {
            Stage::Local => {
                if let Some((_, facts)) = initial.as_ref().and_then(|r| r.as_ref().ok()) {
                    evidence.interfaces = Some(facts.active);
                    evidence.routes = facts
                        .routes_known
                        .then_some((!facts.v4.is_empty(), !facts.v6.is_empty()));
                    let status = diagnostic_engine::local_status(facts.active, evidence.routes);
                    (
                        status,
                        format!(
                            "Активных интерфейсов: {}. Программных / виртуальных: {}. Источник Windows IP Helper.",
                            facts.active, facts.virtual_count
                        ),
                    )
                } else {
                    (
                        Status::Unavailable,
                        "Windows не вернула данные интерфейсов.".into(),
                    )
                }
            }
            Stage::Gateway => {
                let candidate = facts.and_then(|facts| {
                    latency_monitor::gateway(facts, false)
                        .or_else(|| latency_monitor::gateway(facts, true))
                });
                if let Some(address) = candidate {
                    let latency =
                        latency_monitor::series(address, Method::Icmp, 3, 1000, ticket, false)
                            .await?;
                    evidence.gateway = Some((
                        latency.responses,
                        latency.points.len(),
                        latency.stats.spread,
                    ));
                    let status = if latency.responses == 0 {
                        Status::Inconclusive
                    } else {
                        status_for(latency.responses, latency.points.len())
                    };
                    let detail = format!(
                        "ICMP RTT · ответов {}/{}. Отсутствие ICMP может быть политикой шлюза.",
                        latency.responses,
                        latency.points.len()
                    );
                    out.latency = Some(latency);
                    (status, detail)
                } else {
                    (
                        Status::Unavailable,
                        "Установить однозначный следующий узел по таблице маршрутов не удалось."
                            .into(),
                    )
                }
            }
            Stage::Tcp => {
                let v6_only =
                    facts.is_some_and(|f| f.routes_known && f.v4.is_empty() && !f.v6.is_empty());
                let addresses = if v6_only {
                    ["[2606:4700:4700::1111]:443", "[2001:4860:4860::8888]:443"]
                } else {
                    ["1.1.1.1:443", "8.8.8.8:443"]
                };
                let mut ok = 0;
                for value in addresses {
                    check_cancelled(ticket)?;
                    let point = latency_monitor::tcp(value.parse::<SocketAddr>().unwrap()).await;
                    ok += usize::from(point.elapsed_ms.is_some());
                    let result = point
                        .elapsed_ms
                        .map_or_else(|| point.outcome.into(), |ms| format!("{ms:.1} мс"));
                    out.row(stage.title(), value, result);
                }
                evidence.tcp = Some((ok, addresses.len()));
                (
                    status_for(ok, addresses.len()),
                    format!(
                        "TCP-соединение установлено с {ok} из {} целей. HTTP не использовался.",
                        addresses.len()
                    ),
                )
            }
            Stage::Dns => {
                let mut ok = 0;
                let selected_public = Resolver::Cloudflare;
                for domain in ["example.com", "example.net"] {
                    check_cancelled(ticket)?;
                    let sample =
                        dns_benchmark::sample(domain, RecordType::A, &Resolver::System).await;
                    ok += usize::from(sample.success());
                    out.row(
                        stage.title(),
                        format!("Системный · {domain}"),
                        format!("{} · {:.1} мс", sample.code, sample.elapsed_ms),
                    );
                    if config.compare_cloudflare {
                        check_cancelled(ticket)?;
                        let sample =
                            dns_benchmark::sample(domain, RecordType::A, &selected_public).await;
                        out.row(
                            stage.title(),
                            format!("Cloudflare · {domain}"),
                            format!("{} · {:.1} мс", sample.code, sample.elapsed_ms),
                        );
                    }
                }
                evidence.dns = Some((ok, 2));
                (
                    status_for(ok, 2),
                    format!("Системный DNS · получены A-записи для {ok} из 2 контрольных имён."),
                )
            }
            Stage::Tls => {
                let result = tokio::time::timeout(
                    Duration::from_secs(5),
                    tls_inspector::inspect("example.com"),
                )
                .await;
                match result {
                    Ok(Ok(information)) => {
                        evidence.tls = information.tls_verified;
                        let passed = evidence.tls == Some(true);
                        out.rows.extend(information.rows.into_iter().filter(|row| {
                            matches!(
                                row.field.as_str(),
                                "Имя хоста"
                                    | "Доверие"
                                    | "Рукопожатие"
                                    | "Срок действия"
                                    | "Проверка отзыва"
                                    | "TLS"
                                    | "Cipher suite"
                            )
                        }));
                        (
                            if passed {
                                Status::Healthy
                            } else {
                                Status::Warning
                            },
                            if passed {
                                "Доверенное рукопожатие с example.com. Отзыв не проверялся.".into()
                            } else {
                                "Проверка TLS с example.com завершилась ошибкой. Причина в деталях этапа.".into()
                            },
                        )
                    }
                    Ok(Err(error)) => {
                        evidence.tls = Some(false);
                        (
                            Status::Unavailable,
                            format!("{} · {}", error.code, error.message),
                        )
                    }
                    Err(_) => {
                        evidence.tls = Some(false);
                        (Status::Unavailable, "Истекло время ожидания TLS.".into())
                    }
                }
            }
            Stage::Traffic => {
                for _ in 0..2 {
                    check_cancelled(ticket)?;
                    tokio::time::sleep(Duration::from_millis(550)).await;
                    let snapshot;
                    (monitor, snapshot) = telemetry(monitor).await;
                    samples.extend(snapshot);
                }
                if let (Some(first), Ok((_, last))) = (facts, local().await) {
                    if first.counter_scope == last.counter_scope {
                        evidence.errors_delta =
                            last.interface_errors.checked_sub(first.interface_errors);
                    }
                    if let Some(delta) = evidence.errors_delta {
                        out.row(
                            stage.title(),
                            "Прирост ошибок интерфейса по маршруту",
                            delta,
                        );
                    }
                }
                if samples.len() >= 2 {
                    traffic_rows(&mut out, &samples);
                    (Status::Healthy,"Измерены интервалы на системных счётчиках, трафик для этапа не генерировался.".into())
                } else {
                    (
                        Status::Unavailable,
                        "Недостаточно снимков счётчиков Windows.".into(),
                    )
                }
            }
        };
        out.steps.push(Step {
            title: stage.title(),
            status,
            elapsed_ms: start.elapsed().as_millis() as u64,
            detail,
        });
        stages_done += 1;
    }
    if selected.contains(&Stage::Local)
        && let Some(Ok((profile, _))) = initial
    {
        out.rows.extend(profile.rows);
    }
    if (evidence.tcp.is_some_and(|(success, _)| success > 0) || evidence.tls == Some(true))
        && evidence.interfaces.is_some_and(|active| active > 0)
        && evidence.routes.is_some_and(|routes| routes != (true, true))
        && let Some(local) = out
            .steps
            .iter_mut()
            .find(|step| step.title == Stage::Local.title())
    {
        local
            .detail
            .push_str(" Доступ к части контрольных узлов подтверждён независимой пробой.");
    }
    out.findings = diagnostic_engine::evaluate(&evidence);
    out.quality_status = Some(diagnostic_engine::overall(
        out.steps.iter().map(|step| step.status),
        &out.findings,
    ));
    if out.steps.iter().any(|step| {
        matches!(
            step.status,
            Status::Warning | Status::Critical | Status::Unavailable | Status::Inconclusive
        )
    }) {
        out.warnings
            .push("Есть этапы с ограниченным результатом или ошибками.".into());
    }
    out.row("Ограничения","Маршрутизация","Снимок маршрутов Windows меняется при VPN, переподключении или смене семейства. Контрольные адресаты не представляют весь Интернет.");
    Ok(out)
}
