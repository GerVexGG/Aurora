use super::{
    Area, Section, bounded_query,
    contracts::{Availability as A, Device, Finding, Metric, Severity, Timing, safe_text},
    inventory::{Base, GPU},
    providers::{self, string},
    sensors::{SIDECAR, Snapshot},
};
use crate::{
    AppState,
    aurora_core::{contracts::Error, operations::Ticket},
};
use std::{sync::atomic::AtomicBool, time::Duration};

const DXGI: &str = "Windows · DXGI";
const LEVEL: &str = "Windows · D3D11CreateDevice";
const SMI: &str = "Драйвер NVIDIA · nvidia-smi";
const REBAR: &str = "Поставщик GPU / PCIe";

pub(super) fn same_name(left: &str, right: &str) -> bool {
    !left.trim().is_empty()
        && left
            .split_whitespace()
            .map(str::to_ascii_lowercase)
            .eq(right.split_whitespace().map(str::to_ascii_lowercase))
}

fn unique<T>(items: &[T], mut matches: impl FnMut(&T) -> bool) -> Option<&T> {
    let mut hits = items.iter().filter(|item| matches(item));
    let first = hits.next()?;
    hits.next().is_none().then_some(first)
}

fn generation(value: &str) -> Option<u8> {
    value.parse().ok().filter(|n| (1..=7).contains(n))
}
fn width(value: &str) -> Option<u8> {
    value
        .parse()
        .ok()
        .filter(|n| matches!(n, 1 | 2 | 4 | 8 | 12 | 16 | 32))
}
fn speed(gen_value: Option<u8>) -> Option<&'static str> {
    ["2.5", "5", "8", "16", "32", "64", "128"]
        .get(gen_value?.checked_sub(1)? as usize)
        .copied()
}

fn pcie_device(fields: &[&str]) -> Option<(Device, Option<Finding>)> {
    let [name, address, current, lanes, link_max, max_lanes, gpu_max] = fields else {
        return None;
    };
    let name = safe_text(name)?;
    let current = generation(current);
    let maximum = generation(link_max);
    let suffix = (address.len() <= 16
        && address
            .bytes()
            .all(|b| b.is_ascii_hexdigit() || b == b':' || b == b'.'))
    .then_some(*address);
    let mut metrics = vec![
        Metric::number("Текущее поколение", current, "Gen", SMI),
        Metric::number("Текущая скорость на линию", speed(current), "GT/s", SMI),
        Metric::number("Текущие линии", width(lanes), "линий", SMI),
        Metric::number("Максимум соединения GPU и системы", maximum, "Gen", SMI),
        Metric::number(
            "Максимум скорости соединения на линию",
            speed(maximum),
            "GT/s",
            SMI,
        ),
        Metric::number("Максимум линий по драйверу", width(max_lanes), "линий", SMI),
        Metric::number(
            "Максимальное поколение самого GPU",
            generation(gpu_max),
            "Gen",
            SMI,
        ),
        Metric::unavailable(
            "Максимум слота платы",
            SMI,
            A::Unsupported,
            "Для отдельного слота нужны подтверждённые сведения о разводке.",
        ),
    ];
    if let Some(address) = suffix {
        metrics.push(Metric::text("Локальный адрес шины", Some(address), SMI).local_only());
    }
    let finding = current
        .zip(maximum)
        .filter(|(value, max)| value < max)
        .map(|(value, max)| Finding {
            title: format!("{name} · текущий режим PCIe ниже максимального"),
            category: "PCI Express",
            status: Severity::Information,
            source: SMI,
            evidence: format!("Текущий Gen {value}, максимум соединения Gen {max}."),
            explanation: "Скорость соединения может снижаться в простое.",
            confidence: "Высокая для измерения",
            limitations: "Причина текущего режима по одному снимку не определяется.",
            recommendation: "Сравните показания во время обычной нагрузки при необходимости.",
        });
    Some((Device::new(format!("{name} · PCIe"), metrics), finding))
}

pub(super) fn collect(base: &Base, state: &AppState, ticket: &Ticket) -> Result<Section, Error> {
    let snap = Snapshot::read(state);
    let telemetry = snap
        .data
        .as_ref()
        .map_or(&[][..], |data| data.gpus.as_slice());
    let wmi = base.wmi.rows("gpu");
    static DXGI_JOB: AtomicBool = AtomicBool::new(false);
    let (dxgi, dxgi_timing) = bounded_query(
        &DXGI_JOB,
        DXGI,
        Duration::from_secs(4),
        ticket,
        crate::gpu_fallback::query_dxgi_diagnostics,
    )?;
    let dxgi = dxgi.unwrap_or_default();
    let mut devices = Vec::new();
    for adapter in dxgi.iter().take(32) {
        let Some(name) = safe_text(&adapter.name) else {
            continue;
        };
        let stable = unique(&dxgi, |a| same_name(&a.name, &name)).is_some();
        let driver = stable
            .then(|| {
                unique(wmi, |row| {
                    string(row, "Name").is_some_and(|n| same_name(&n, &name))
                })
            })
            .flatten();
        let reading = (stable && !adapter.is_software)
            .then(|| unique(telemetry, |g| same_name(&g.name, &name)))
            .flatten();
        let mut metrics = vec![
            Metric::text("Производитель", Some(&adapter.vendor), DXGI),
            Metric::text(
                "Тип адаптера DXGI",
                Some(if adapter.is_software {
                    "Программный"
                } else {
                    "Аппаратный по DXGI"
                }),
                DXGI,
            ),
            Metric::number("Выделенная видеопамять", adapter.vram_total_mb, "MiB", DXGI),
            Metric::number(
                "Общая системная память (лимит DXGI)",
                adapter.shared_total_mb,
                "MiB",
                DXGI,
            ),
            Metric::text(
                "DirectX Feature Level (проверка D3D11)",
                adapter.feature_level,
                LEVEL,
            ),
        ];
        metrics.extend(adapter_details(driver, base.wmi.status("gpu")));
        if !adapter.is_software {
            metrics.extend(snap.gpu(reading));
        }
        devices.push(Device::new(name, metrics));
    }
    for row in wmi.iter().take(32) {
        let Some(name) = string(row, "Name") else {
            continue;
        };
        if dxgi.iter().any(|a| same_name(&a.name, &name)) {
            continue;
        }
        let stable = unique(wmi, |r| {
            string(r, "Name").is_some_and(|n| same_name(&n, &name))
        })
        .is_some();
        let mut metrics = adapter_details(Some(row), base.wmi.status("gpu"));
        metrics.push(Metric::text(
            "Производитель",
            string(row, "AdapterCompatibility"),
            GPU,
        ));
        metrics.extend(
            snap.gpu(
                stable
                    .then(|| unique(telemetry, |g| same_name(&g.name, &name)))
                    .flatten(),
            ),
        );
        devices.push(Device::new(name, metrics));
    }
    if devices.is_empty() {
        devices.push(Device::new(
            "Графические адаптеры",
            vec![Metric::text("Адаптеры", None::<String>, DXGI).provider(dxgi_timing.status)],
        ));
    }
    let mut section = Section::new(
        Area::Graphics,
        devices,
        dxgi_timing.status != A::Available || base.wmi.status("gpu") != A::Available,
    );
    section.timings.push(dxgi_timing);
    let mut command = crate::windows_host::system_command("nvidia-smi");
    command.args(["--query-gpu=name,pci.bus_id,pcie.link.gen.current,pcie.link.width.current,pcie.link.gen.max,pcie.link.width.max,pcie.link.gen.gpumax", "--format=csv,noheader,nounits"]);
    let reading = providers::run(&mut command, ticket, Duration::from_secs(4))?;
    section.timings.push(Timing {
        source: SMI,
        duration_ms: reading.duration_ms,
        status: reading.status,
    });
    let mut connections = 0;
    if reading.status == A::Available {
        for line in String::from_utf8_lossy(&reading.bytes).lines().take(32) {
            let cells: Vec<_> = line.split(',').map(str::trim).collect();
            if let Some((card, finding)) = pcie_device(&cells) {
                section.devices.push(card);
                section.findings.extend(finding);
                connections += 1;
            }
        }
    }
    if connections == 0 {
        section.devices.push(Device::new("PCI Express", vec![Metric::unavailable("Конфигурация", SMI,
            if reading.status == A::Available { A::Unknown } else { reading.status },
            "Локальный драйвер NVIDIA не предоставил данные соединения. Для остальных поставщиков этот источник неприменим.")]));
    }
    Ok(section)
}

fn adapter_details(row: Option<&serde_json::Value>, status: A) -> Vec<Metric> {
    vec![
        Metric::text(
            "Версия драйвера",
            row.and_then(|r| string(r, "DriverVersion")),
            GPU,
        )
        .provider(status),
        Metric::text("Дата драйвера", row.and_then(|r| string(r, "Date")), GPU).provider(status),
        Metric::unavailable(
            "Архитектура GPU",
            GPU,
            A::Unsupported,
            "Для идентификации архитектуры нужны данные поставщика.",
        ),
        Metric::unavailable(
            "Resizable BAR · поддержка GPU",
            REBAR,
            A::Unsupported,
            "Источник поддержки для этой видеокарты недоступен.",
        ),
        Metric::unavailable(
            "Resizable BAR · поддержка драйвера",
            REBAR,
            A::Unsupported,
            "Доступные источники драйвера не предоставляют подтверждение поддержки.",
        ),
        Metric::unavailable(
            "Resizable BAR · активно",
            REBAR,
            A::Unsupported,
            "Доступные поля NVIDIA не определяют это состояние. BAR1 не подтверждает активность.",
        ),
        Metric::unavailable(
            "Температурный или энергетический лимит активен",
            SIDECAR,
            A::Unsupported,
            "Sidecar не сообщает подтверждённый статус срабатывания ограничителей GPU.",
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_unique_match_or_none() {
        let names = ["NVIDIA Model", "Intel Graphics", "NVIDIA Model"];
        assert!(unique(&names, |s| same_name(s, "nvidia model")).is_none());
        assert_eq!(
            unique(&names, |s| same_name(s, "Intel   Graphics")),
            Some(&"Intel Graphics")
        );
        assert!(!same_name("NVIDIA Model", "Model"));
    }
    #[test]
    fn low_pcie_generation_is_informational() {
        let (_, finding) =
            pcie_device(&["Fixture", "00000000:01:00.0", "1", "16", "4", "16", "4"]).unwrap();
        assert_eq!(finding.unwrap().status, Severity::Information);
        assert_eq!(speed(Some(1)), Some("2.5"));
        assert_eq!(adapter_details(None, A::Unknown)[5].value, None);
    }
}
