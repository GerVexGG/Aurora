use super::{Output, error, invalid};
use crate::aurora_core::contracts::{Category, Error};
use reqwest::{Client, redirect::Policy};
use serde_json::Value;
use std::{net::IpAddr, time::Duration};

fn public_ip(value: &str) -> Result<IpAddr, Error> {
    let ip: IpAddr = value
        .trim()
        .parse()
        .map_err(|_| invalid("Укажите IPv4 или IPv6."))?;
    let public = match ip {
        IpAddr::V4(ip) => !matches!(
            ip.octets(),
            [0 | 10 | 127 | 224..=255, ..]
                | [100, 64..=127, ..]
                | [169, 254, ..]
                | [172, 16..=31, ..]
                | [192, 0, 0 | 2, _]
                | [192, 88, 99, _]
                | [192, 168, ..]
                | [198, 18 | 19, ..]
                | [198, 51, 100, _]
                | [203, 0, 113, _]
        ),
        IpAddr::V6(ip) => {
            let [a, b, ..] = ip.segments();
            a & 0xe000 == 0x2000
                && !(a == 0x2001 && (b < 0x0200 || b == 0x0db8))
                && a != 0x2002
                && !(a == 0x3fff && b < 0x1000)
                && a != 0x3ffe
        }
    };
    if public {
        Ok(ip)
    } else {
        Err(invalid(
            "Частные, локальные и специальные IP внешнему сервису не передаются.",
        ))
    }
}

fn service_error() -> Error {
    error(
        "ip_provider_unavailable",
        Category::DependencyUnavailable,
        "Сервис сведений об IP недоступен.",
    )
}
fn format_error() -> Error {
    error(
        "ip_provider_response",
        Category::PartialFailure,
        "Сервис сведений об IP вернул неожиданный формат.",
    )
}
async fn get(client: &Client, url: &str) -> Result<Value, Error> {
    let mut response = client
        .get(url)
        .send()
        .await
        .map_err(|error| {
            if error.is_timeout() {
                super::error(
                    "ip_provider_timeout",
                    Category::Timeout,
                    "Сервис сведений об IP не ответил вовремя.",
                )
            } else {
                service_error()
            }
        })?
        .error_for_status()
        .map_err(|_| service_error())?;
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| service_error())? {
        if bytes.len().saturating_add(chunk.len()) > 128 * 1024 {
            return Err(format_error());
        }
        bytes.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&bytes).map_err(|_| format_error())
}
async fn ripe(client: &Client, call: &str, resource: &str, extra: &str) -> Result<Value, Error> {
    let url = format!("https://stat.ripe.net/data/{call}/data.json?resource={resource}{extra}");
    let value = get(client, &url).await?;
    if value.get("status").and_then(Value::as_str) != Some("ok") || !value["data"].is_object() {
        return Err(format_error());
    }
    Ok(value)
}
fn text(value: &Value) -> Option<String> {
    let field = value.as_str()?.trim();
    (!field.is_empty() && field != "?").then(|| field.chars().take(256).collect())
}

pub(super) async fn lookup(address: &str, current: bool) -> Result<Output, Error> {
    let initial = if current {
        None
    } else {
        Some(public_ip(address)?)
    };
    let client = Client::builder()
        .https_only(true)
        .redirect(Policy::none())
        .no_proxy()
        .connect_timeout(Duration::from_secs(4))
        .timeout(Duration::from_secs(5))
        .build()
        .map_err(|_| service_error())?;
    let ip = if let Some(ip) = initial {
        ip
    } else {
        let value = get(&client, "https://api64.ipify.org?format=json").await?;
        public_ip(value["ip"].as_str().ok_or_else(format_error)?).map_err(|_| format_error())?
    };
    let address = ip.to_string();
    let mut out = Output::default();
    let section = "IP Profile";
    out.row(section, "Публичный IP", &address);
    out.row(
        section,
        "Источник",
        if current {
            "ipify (выходной IP) · RIPEstat · системный DNS (PTR)"
        } else {
            "RIPEstat · системный DNS (PTR)"
        },
    );
    let (network, registry, geography, reverse) = tokio::join!(
        ripe(&client, "network-info", &address, ""),
        ripe(&client, "rir", &address, "&lod=2"),
        ripe(&client, "maxmind-geo-lite", &address, ""),
        tokio::time::timeout(
            Duration::from_secs(3),
            super::dns_lookup::lookup(
                &address,
                super::dns_lookup::RecordType::Ptr,
                super::dns_lookup::Resolver::System
            )
        )
    );
    let network = match network {
        Ok(value) => value,
        Err(error) if !current && registry.is_err() && geography.is_err() => return Err(error),
        Err(_) => {
            out.row(
                section,
                "Данные маршрутизации",
                "RIPEstat Network Info недоступен",
            );
            out.warnings
                .push("Данные маршрутизации IP недоступны.".into());
            Value::Null
        }
    };
    let carrier = "IP Carrier";
    let prefix = text(&network["data"]["prefix"]);
    if let Some(prefix) = &prefix {
        out.row(carrier, "Объявляемый префикс", prefix);
    }
    if let Some(time) = text(&network["data_call_status_timestamp"]) {
        out.row(carrier, "Снимок маршрутизации RIPEstat", time);
    }
    let asns: Vec<_> = network["data"]["asns"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|asn| {
            asn.as_u64()
                .and_then(|n| u32::try_from(n).ok())
                .or_else(|| asn.as_str()?.parse::<u32>().ok())
        })
        .take(4)
        .collect();
    if asns.is_empty() {
        out.row(carrier, "ASN", "Н/Д");
    }
    for asn in asns {
        let tag = format!("AS{asn}");
        out.row(carrier, "ASN", &tag);
        match ripe(&client, "as-overview", &tag, "").await {
            Ok(value) => {
                if let Some(holder) = text(&value["data"]["holder"]) {
                    out.row(
                        carrier,
                        format!("{tag} · держатель ASN / организация"),
                        holder,
                    );
                }
                if let Some(time) = text(&value["data"]["query_endtime"]) {
                    out.row(carrier, format!("{tag} · данные на"), time);
                }
            }
            Err(_) => {
                out.row(
                    carrier,
                    format!("{tag} · организация"),
                    "Сервис регистрации недоступен",
                );
                out.warnings
                    .push("Сведения об организации AS недоступны.".into());
            }
        }
    }
    if let Ok(registry) = registry {
        for row in registry["data"]["rirs"]
            .as_array()
            .into_iter()
            .flatten()
            .take(5)
        {
            if let Some(rir) = text(&row["rir"]) {
                let country = text(&row["country"]).unwrap_or_else(|| "Н/Д".into());
                out.row(
                    carrier,
                    "RIR / страна регистрации",
                    format!("{rir} · {country}"),
                );
            }
        }
        if let Some(date) = text(&registry["data"]["latest"]) {
            out.row(carrier, "Дата данных RIR", date);
        }
    }
    if let Ok(geography) = geography {
        for location in geography["data"]["located_resources"]
            .as_array()
            .into_iter()
            .flatten()
            .flat_map(|item| item["locations"].as_array().into_iter().flatten())
            .take(8)
        {
            for (field, label) in [
                ("country", "Страна узла"),
                ("region", "Регион узла"),
                ("city", "Приблизительный город"),
            ] {
                if let Some(value) = text(&location[field]) {
                    out.row(section, label, value);
                }
            }
        }
        if let Some(date) = text(&geography["data"]["result_time"]) {
            out.row(section, "Дата GeoLite", date);
        }
    }
    if let Ok(Ok(reverse)) = reverse {
        for record in reverse
            .rows
            .into_iter()
            .filter(|row| row.ttl.is_some() && row.field.ends_with(" · PTR"))
            .take(16)
        {
            out.row(section, "Обратное DNS-имя", record.value);
        }
    }
    if !out.rows.iter().any(|row| row.field == "Обратное DNS-имя") {
        out.row(section, "Обратное DNS-имя", "Н/Д");
    }
    if !out.rows.iter().any(|row| row.field == "Страна узла") {
        out.row(
            section,
            "Геолокация узла",
            "GeoLite не вернул подтверждённую страну",
        );
    }
    Ok(out)
}

#[test]
fn only_public_literals_can_reach_ip_services() {
    for ip in [
        "10.0.0.1",
        "127.0.0.1",
        "100.67.1.2",
        "192.0.2.42",
        "198.18.0.1",
        "::1",
        "::ffff:1.1.1.1",
        "2001:db8::1",
        "fd00::1",
        "bad",
    ] {
        assert!(public_ip(ip).is_err(), "{ip}");
    }
    assert!(public_ip("1.1.1.1").is_ok());
    assert!(public_ip("2606:4700:4700::1111").is_ok());
}
