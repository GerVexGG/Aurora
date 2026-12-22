use super::{
    Output, check_cancelled, error, invalid,
    statistics::{self, Stats},
};
use crate::aurora_core::{
    contracts::{Category, Error, now},
    operations::Ticket,
};
use serde::{Deserialize, Serialize};
use std::{
    net::{IpAddr, SocketAddr},
    time::{Duration, Instant},
};
use tokio::net::{TcpStream, lookup_host};

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Method {
    Icmp,
    Tcp,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Target {
    Gateway,
    Preset,
    Custom,
}

#[derive(Deserialize)]
pub(crate) struct Config {
    target: Target,
    address: String,
    method: Method,
    #[serde(default)]
    ipv6: bool,
    seconds: u8,
}

#[derive(Serialize)]
pub(super) struct Point {
    pub time_ms: u64,
    pub elapsed_ms: Option<f64>,
    pub outcome: &'static str,
}

#[derive(Serialize)]
pub(super) struct Latency {
    pub target: String,
    pub method: Method,
    pub points: Vec<Point>,
    pub stats: Stats,
    pub timeouts: usize,
    pub responses: usize,
    pub response_pct: f64,
}

impl Latency {
    fn from_points(target: String, method: Method, points: Vec<Point>) -> Self {
        let responses = points.iter().filter(|pt| pt.elapsed_ms.is_some()).count();
        let timeouts = points.iter().filter(|pt| pt.outcome == "timeout").count();
        let stats = statistics::summarize(points.iter().filter_map(|pt| pt.elapsed_ms));
        let response_pct = responses as f64 * 100.0 / points.len().max(1) as f64;
        Self {
            target,
            method,
            points,
            stats,
            timeouts,
            responses,
            response_pct,
        }
    }
}

pub(super) async fn tcp(address: SocketAddr) -> Point {
    let start = Instant::now();
    let time_ms = now();
    let (elapsed_ms, outcome) =
        match tokio::time::timeout(Duration::from_millis(850), TcpStream::connect(address)).await {
            Ok(Ok(_)) => (Some(start.elapsed().as_secs_f64() * 1000.0), "reply"),
            Ok(Err(err)) if err.kind() == std::io::ErrorKind::TimedOut => (None, "timeout"),
            Ok(Err(_)) => (None, "connection_error"),
            Err(_) => (None, "timeout"),
        };
    Point {
        time_ms,
        elapsed_ms,
        outcome,
    }
}

async fn ping(address: SocketAddr) -> Point {
    let time_ms = now();
    let reply =
        tokio::task::spawn_blocking(move || crate::net_monitor::diagnostic_ping(address, 650))
            .await;
    let (elapsed_ms, outcome) = match reply {
        Ok(Ok(ms)) => (Some(f64::from(ms)), "reply"),
        Ok(Err("timeout")) => (None, "timeout"),
        Ok(Err(reason)) => (None, reason),
        Err(_) => (None, "unavailable"),
    };
    Point {
        time_ms,
        elapsed_ms,
        outcome,
    }
}

pub(super) fn gateway(facts: &crate::net_monitor::LocalFacts, ipv6: bool) -> Option<SocketAddr> {
    let routes = if ipv6 { &facts.v6 } else { &facts.v4 };
    // Equal-cost next hops are ambiguous. Avoid silently picking an interface.
    let first = routes.first()?;
    if routes
        .iter()
        .skip(1)
        .take_while(|route| route.1 == first.1)
        .any(|route| route.0 != first.0)
        || first.0.ip().is_unspecified()
    {
        return None;
    }
    Some(first.0)
}

pub(super) async fn series(
    address: SocketAddr,
    method: Method,
    count: u8,
    pacing_ms: u64,
    ticket: &Ticket,
    report_progress: bool,
) -> Result<Latency, Error> {
    let mut points = Vec::with_capacity(usize::from(count));
    for i in 0..count {
        check_cancelled(ticket)?;
        if report_progress {
            ticket.progress(
                "Серия измерений задержки",
                Some((u16::from(i) * 100 / u16::from(count)) as u8),
            );
        }
        let allotted = Instant::now();
        points.push(match method {
            Method::Icmp => ping(address).await,
            Method::Tcp => tcp(address).await,
        });
        if i + 1 < count {
            tokio::time::sleep(Duration::from_millis(pacing_ms).saturating_sub(allotted.elapsed()))
                .await;
        }
    }
    Ok(Latency::from_points(
        address.ip().to_string(),
        method,
        points,
    ))
}

async fn explicit_address(input: &str, ipv6: bool) -> Result<SocketAddr, Error> {
    let input = input.trim();
    if let Ok(ip) = input.parse::<IpAddr>() {
        if ip.is_unspecified()
            || ip.is_multicast()
            || ip == IpAddr::V4(std::net::Ipv4Addr::BROADCAST)
        {
            return Err(invalid("Укажите одиночный адрес узла."));
        }
        return Ok(SocketAddr::new(ip, 443));
    }
    if input.is_empty()
        || input.len() > 255
        || !input.contains('.')
        || input.contains(['\\', '/', ':', '@', '?', '#', '%', '*'])
        || input.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        return Err(invalid("Укажите один IP-адрес или домен без URL и порта."));
    }
    let url =
        url::Url::parse(&format!("https://{input}")).map_err(|_| invalid("Некорректный домен."))?;
    let host = url.host_str().ok_or_else(|| invalid("Домен не указан."))?;
    tokio::time::timeout(Duration::from_secs(3), lookup_host((host, 443)))
        .await
        .map_err(|_| {
            error(
                "latency_dns_timeout",
                Category::Timeout,
                "DNS не ответил вовремя.",
            )
        })?
        .ok()
        .and_then(|mut addresses| addresses.find(|a| a.is_ipv6() == ipv6))
        .ok_or_else(|| {
            error(
                "latency_dns",
                Category::DependencyUnavailable,
                "DNS не вернул адрес выбранного семейства.",
            )
        })
}

pub(super) async fn run(config: Config, ticket: &Ticket) -> Result<Output, Error> {
    if !(5..=30).contains(&config.seconds) {
        return Err(invalid(
            "Длительность наблюдения должна быть от 5 до 30 секунд.",
        ));
    }
    let address = match config.target {
        Target::Gateway => {
            if matches!(config.method, Method::Tcp) {
                return Err(invalid("Для шлюза используется ICMP."));
            }
            let facts = tokio::task::spawn_blocking(crate::net_monitor::local_network_facts)
                .await
                .map_err(|_| {
                    error(
                        "network_worker",
                        Category::InternalError,
                        "Не удалось прочитать маршруты.",
                    )
                })??;
            gateway(&facts, config.ipv6).ok_or_else(|| {
                error(
                    "latency_gateway",
                    Category::DependencyUnavailable,
                    "Нет однозначного шлюза выбранного семейства.",
                )
            })?
        }
        Target::Preset => {
            if config.ipv6 {
                "[2606:4700:4700::1111]:443".parse().unwrap()
            } else {
                "1.1.1.1:443".parse().unwrap()
            }
        }
        Target::Custom => explicit_address(&config.address, config.ipv6).await?,
    };
    let mut out = Output::default();
    let started = Instant::now();
    let mut measured = series(address, config.method, config.seconds, 1000, ticket, true).await?;
    // An observation includes the last interval. No additional probe is sent.
    tokio::time::sleep(
        Duration::from_secs(u64::from(config.seconds)).saturating_sub(started.elapsed()),
    )
    .await;
    if matches!(config.target, Target::Custom) && config.address.trim().parse::<IpAddr>().is_err() {
        measured.target = format!("{} · {}", config.address.trim(), measured.target);
    }
    out.row(
        "Монитор задержки",
        "Метод",
        match config.method {
            Method::Icmp => "ICMP RTT",
            Method::Tcp => "TCP connect, порт 443",
        },
    );
    out.row(
        "Монитор задержки",
        "Интервал",
        "До одного запроса в секунду. Разброс — максимум минус минимум.",
    );
    out.row(
        "Монитор задержки",
        "Ограничение",
        "ICMP может фильтроваться. Для TCP показана доля успешных соединений.",
    );
    if measured.responses < measured.points.len() {
        out.warnings
            .push("Часть измерений не получила ответ.".into());
    }
    out.latency = Some(measured);
    Ok(out)
}
