use super::{
    Output,
    dns_lookup::{self, RecordType, Resolver},
    invalid,
    statistics::{self, Stats},
};
use crate::aurora_core::{
    contracts::{Category, Error},
    operations::Ticket,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashSet},
    time::{Duration, Instant},
};

const DOMAINS: [&str; 2] = ["example.com", "example.net"];
const TIMEOUT: Duration = Duration::from_millis(1200);
const PACE: Duration = Duration::from_millis(125);

#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, PartialEq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Provider {
    System,
    Cloudflare,
    Google,
    Quad9,
    Adguard,
}

impl Provider {
    fn resolve(self, ipv6: bool) -> Result<Participant, Error> {
        let (label, addr) = match (self, ipv6) {
            (Self::System, _) => ("Системный DNS Windows", None),
            (Self::Cloudflare, false) => ("Cloudflare", Some("1.1.1.1")),
            (Self::Cloudflare, true) => ("Cloudflare", Some("2606:4700:4700::1111")),
            (Self::Google, false) => ("Google Public DNS", Some("8.8.8.8")),
            (Self::Google, true) => ("Google Public DNS", Some("2001:4860:4860::8888")),
            (Self::Quad9, false) => ("Quad9", Some("9.9.9.9")),
            (Self::Quad9, true) => ("Quad9", Some("2620:fe::fe")),
            (Self::Adguard, false) => ("AdGuard DNS", Some("94.140.14.14")),
            (Self::Adguard, true) => ("AdGuard DNS", Some("2a10:50c0::ad1:ff")),
        };
        let resolver = match addr {
            Some(address) => Resolver::Custom {
                address: address.into(),
            },
            None => Resolver::System,
        };
        Participant::new(label, resolver)
    }
}

#[derive(Deserialize)]
pub(crate) struct Config {
    providers: Vec<Provider>,
    custom: Vec<String>,
    #[serde(default)]
    ipv6: bool,
    rounds: u8,
}

struct Participant {
    label: String,
    endpoint: Option<String>,
    resolver: Resolver,
}
impl Participant {
    fn new(label: &str, resolver: Resolver) -> Result<Self, Error> {
        let (_, address) = resolver.endpoint()?;
        Ok(Self {
            label: label.into(),
            endpoint: address.map(|ip| ip.to_string()),
            resolver,
        })
    }
}

#[derive(Serialize)]
pub(super) struct BenchRow {
    pub label: String,
    pub endpoint: Option<String>,
    pub protocol: String,
    pub total: usize,
    pub successful: usize,
    pub errors: usize,
    pub timeouts: usize,
    pub success_pct: f64,
    pub stats: Stats,
    pub first: Stats,
    pub repeated: Stats,
    pub failures: BTreeMap<String, usize>,
    pub recommendation: Vec<&'static str>,
}

#[derive(Default)]
struct Series {
    first: Vec<f64>,
    repeated: Vec<f64>,
    failures: BTreeMap<String, usize>,
    transports: Vec<String>,
    timeouts: usize,
}

impl Series {
    fn push(&mut self, round: u8, sample: Sample) {
        if let Some(transport) = sample.transport
            && !self.transports.contains(&transport)
        {
            self.transports.push(transport);
        }
        if sample.code == "NOERROR" {
            if round == 0 {
                &mut self.first
            } else {
                &mut self.repeated
            }
            .push(sample.elapsed_ms);
        } else {
            self.timeouts += usize::from(sample.timeout);
            *self.failures.entry(sample.code).or_default() += 1;
        }
    }
    fn finish(self, p: Participant, total: usize) -> BenchRow {
        let successful = self.first.len() + self.repeated.len();
        let protocol = if self.transports.is_empty() {
            if p.endpoint.is_some() {
                "Прямой DNS · UDP, при TC TCP".into()
            } else {
                "DNS Client Windows".into()
            }
        } else {
            self.transports.join(" / ")
        };
        BenchRow {
            label: p.label,
            endpoint: p.endpoint,
            protocol,
            total,
            successful,
            errors: total - successful - self.timeouts,
            timeouts: self.timeouts,
            success_pct: successful as f64 * 100.0 / total as f64,
            stats: statistics::summarize(self.first.iter().chain(&self.repeated).copied()),
            first: statistics::summarize(self.first),
            repeated: statistics::summarize(self.repeated),
            failures: self.failures,
            recommendation: Vec::new(),
        }
    }
}

pub(super) struct Sample {
    pub code: String,
    pub elapsed_ms: f64,
    transport: Option<String>,
    timeout: bool,
}
impl Sample {
    pub fn success(&self) -> bool {
        self.code == "NOERROR"
    }
}

pub(super) async fn sample(domain: &str, rr: RecordType, resolver: &Resolver) -> Sample {
    let start = Instant::now();
    let (code, transport, timeout) =
        match tokio::time::timeout(TIMEOUT, dns_lookup::measure(domain, rr, resolver)).await {
            Err(_) => ("Timeout".into(), None, true),
            Ok(Err(err)) => (err.code, None, err.category == Category::Timeout),
            Ok(Ok(result)) => (
                if result.code == "NOERROR" && !result.has_record {
                    "NODATA".into()
                } else {
                    result.code
                },
                Some(result.transport.into()),
                false,
            ),
        };
    Sample {
        code,
        elapsed_ms: start.elapsed().as_secs_f64() * 1000.0,
        transport,
        timeout,
    }
}

fn recommend(rows: &mut [BenchRow]) {
    // Keep the Windows client, IPv4, IPv6 and TCP fallbacks in separate comparison groups.
    let mut groups = BTreeMap::<(u8, String), Vec<usize>>::new();
    for (i, row) in rows.iter_mut().enumerate() {
        if row.successful == 0 {
            row.recommendation.push("Недоступный в этой серии");
        } else if row.successful < 4 || row.successful != row.total {
            row.recommendation
                .push("Недостаточно данных для рекомендации");
        }
        let family = row
            .endpoint
            .as_ref()
            .map_or(0, |ip| if ip.contains(':') { 6 } else { 4 });
        groups
            .entry((family, row.protocol.clone()))
            .or_default()
            .push(i);
    }
    for group in groups.values().filter(|group| group.len() > 1) {
        let loss = group
            .iter()
            .map(|&i| rows[i].errors + rows[i].timeouts)
            .min()
            .unwrap_or_default();
        if group.iter().any(|&i| rows[i].successful > 0) {
            for &i in group {
                let row = &mut rows[i];
                if row.successful > 0 && row.errors + row.timeouts == loss {
                    row.recommendation
                        .push("Наименьшее количество ошибок и таймаутов");
                }
            }
        }
        let eligible: Vec<_> = group
            .iter()
            .copied()
            .filter(|&i| rows[i].successful == rows[i].total && rows[i].successful >= 4)
            .collect();
        if eligible.len() < 2 {
            continue;
        }
        let fastest = eligible
            .iter()
            .map(|&i| rows[i].stats.median.unwrap_or(f64::INFINITY))
            .fold(f64::INFINITY, f64::min);
        let stable = eligible
            .iter()
            .map(|&i| rows[i].stats.spread.unwrap_or(f64::INFINITY))
            .fold(f64::INFINITY, f64::min);
        for i in eligible {
            if rows[i].stats.median == Some(fastest) {
                rows[i]
                    .recommendation
                    .push("Самый быстрый по медиане в группе");
            }
            if rows[i].stats.spread == Some(stable) {
                rows[i].recommendation.push("Наиболее стабильный в серии");
            }
        }
    }
}

pub(super) async fn run(config: Config, ticket: &Ticket) -> Result<Output, Error> {
    if !(2..=5).contains(&config.rounds) || config.providers.len() > 5 || config.custom.len() > 3 {
        return Err(invalid(
            "Выберите 2–5 серий и до трёх пользовательских DNS.",
        ));
    }
    let mut participants = Vec::new();
    let mut providers = HashSet::new();
    let mut addresses = HashSet::new();
    for provider in config.providers {
        if providers.insert(provider) {
            let entry = provider.resolve(config.ipv6)?;
            if let Some(addr) = &entry.endpoint {
                addresses.insert(addr.clone());
            }
            participants.push(entry);
        }
    }
    for address in config.custom {
        let entry = Participant::new("Пользовательский", Resolver::Custom { address })?;
        if entry
            .endpoint
            .as_ref()
            .is_some_and(|addr| addresses.insert(addr.clone()))
        {
            participants.push(entry);
        }
    }
    if participants.is_empty() {
        return Err(invalid("Выберите хотя бы один резолвер."));
    }
    let count = participants.len();
    let mut series: Vec<_> = (0..count).map(|_| Series::default()).collect();
    let mut done = 0;
    let total = count * DOMAINS.len() * usize::from(config.rounds);
    for round in 0..config.rounds {
        for domain in DOMAINS {
            for index in 0..count {
                let i = (index + usize::from(round)) % count;
                super::check_cancelled(ticket)?;
                let caption = format!("Серия {} из {}", round + 1, config.rounds);
                ticket.progress(&caption, Some((done * 100 / total) as u8));
                let result = sample(domain, RecordType::A, &participants[i].resolver).await;
                series[i].push(round, result);
                done += 1;
                if done < total {
                    tokio::time::sleep(PACE).await;
                }
            }
        }
    }
    let trials = usize::from(config.rounds) * DOMAINS.len();
    let mut rows: Vec<_> = series
        .into_iter()
        .zip(participants)
        .map(|(series, p)| series.finish(p, trials))
        .collect();
    recommend(&mut rows);
    let failures = rows
        .iter()
        .map(|row| row.errors + row.timeouts)
        .sum::<usize>();
    let mut out = Output {
        benchmark: rows,
        ..Default::default()
    };
    out.row("DNS Benchmark", "Запросов запланировано", total);
    out.row("DNS Benchmark", "Кеш и достоверность", "Первый проход наблюдаемый, состояние удалённого кеша неизвестно. P95 при 4–10 попытках ориентировочный. Метрики только по ответам, доля успеха по всем попыткам.");
    if failures > 0 {
        out.warnings
            .push("В DNS Benchmark есть неуспешные запросы.".into());
    }
    Ok(out)
}

#[test]
fn one_success_with_many_timeouts_cannot_win() {
    let p = || Participant {
        label: "fixture".into(),
        endpoint: Some("127.0.0.1".into()),
        resolver: Resolver::System,
    };
    let mut rows = vec![
        Series {
            first: vec![0.1],
            timeouts: 3,
            ..Default::default()
        }
        .finish(p(), 4),
        Series {
            first: vec![4.; 4],
            ..Default::default()
        }
        .finish(p(), 4),
    ];
    recommend(&mut rows);
    assert_eq!(rows[0].success_pct, 25.0);
    assert!(rows[0].recommendation[0].contains("Недостаточно"));
    assert!(
        rows.iter()
            .flat_map(|x| &x.recommendation)
            .all(|x| !x.contains("Самый быстрый"))
    );
}
