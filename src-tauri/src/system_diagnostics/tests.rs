use super::*;
use crate::aurora_core::operations::Core;

fn outcome<T>(value: T) -> Done<T> {
    Done::new(value, Outcome::counts("Fixture", 1, 0, None))
}

#[test]
fn timed_out_provider_allows_partial_results_and_does_not_start_another_worker() {
    static ACTIVE: AtomicBool = AtomicBool::new(false);
    let (release, wait) = mpsc::channel();
    let core = Arc::new(Core::new(None));
    core.run(Kind::SystemDiagnostics, true, Arc::new(|| {}), |ticket| {
        let (value, timing) = bounded_query(
            &ACTIVE,
            "fixture",
            Duration::from_millis(10),
            ticket,
            move || wait.recv(),
        )?;
        assert!(value.is_none());
        assert_eq!(timing.status, Availability::Timeout);
        let (value, timing) = bounded_query(
            &ACTIVE,
            "fixture",
            Duration::from_millis(10),
            ticket,
            || panic!("duplicate worker"),
        )?;
        assert!(value.is_none());
        assert_eq!(timing.status, Availability::ServiceUnavailable);
        release.send(()).unwrap();
        Ok(outcome(()))
    })
    .map_err(|failure| failure.error)
    .unwrap();
}

#[test]
fn cancellation_stops_waiting_and_is_persisted_in_safe_history() {
    static ACTIVE: AtomicBool = AtomicBool::new(false);
    let directory = tempfile::tempdir().unwrap();
    let history = directory.path().join("history.json");
    let core = Arc::new(Core::new(Some(history.clone())));
    let (entered, id) = mpsc::sync_channel(1);
    let (release, blocked) = mpsc::channel();
    let worker = {
        let core = core.clone();
        std::thread::spawn(move || {
            core.run(Kind::SystemDiagnostics, true, Arc::new(|| {}), |ticket| {
                let job = ticket.id().to_owned();
                let (value, _) = bounded_query(
                    &ACTIVE,
                    "fixture",
                    Duration::from_secs(5),
                    ticket,
                    move || {
                        entered.send(job).unwrap();
                        blocked.recv()
                    },
                )?;
                Ok(outcome(value))
            })
        })
    };
    let id = id.recv_timeout(Duration::from_secs(2)).unwrap();
    let started = Instant::now();
    core.cancel(&id, &|| {}).unwrap();
    let failure = worker.join().unwrap().expect_err("cancelled");
    let elapsed = started.elapsed();
    eprintln!(
        "controlled cancellation completed in {} ms",
        elapsed.as_millis()
    );
    assert_eq!(failure.error.category, Category::Cancelled);
    assert!(elapsed < Duration::from_secs(2));
    release.send(()).unwrap();
    let stored = std::fs::read_to_string(history).unwrap();
    assert!(stored.contains("system_diagnostics") && stored.contains("cancelled"));
    assert!(!stored.contains("private-hardware-id"));
}

#[test]
fn report_manager_writes_three_local_formats_from_the_same_sanitized_snapshot() {
    let directory = tempfile::tempdir().unwrap();
    let mut cache = Cache::default();
    cache.sections.insert(
        Area::Overview,
        Arc::new(Section::new(
            Area::Overview,
            vec![Device::new(
                "Fixture <GPU>",
                vec![
                    contracts::Metric::text("Модель", Some("=fixture"), "fixture"),
                    contracts::Metric::text(
                        "Локальный адрес шины",
                        Some("private-hardware-id"),
                        "fixture",
                    )
                    .local_only(),
                ],
            )],
            false,
        )),
    );
    let report = Report::from_cache(&cache);
    let rows = report.rows();
    let core = Arc::new(Core::new(None));
    for format in [ReportFormat::Csv, ReportFormat::Json, ReportFormat::Html] {
        let path = core
            .run(Kind::HardwareReport, true, Arc::new(|| {}), |ticket| {
                let path = reports::export_details(
                    directory.path(),
                    "hardware",
                    ticket,
                    format,
                    &report,
                    &[
                        "Раздел",
                        "Устройство",
                        "Показатель",
                        "Значение",
                        "Единица",
                        "Статус",
                        "Источник",
                        "Подробности",
                        "Время",
                    ],
                    &rows,
                )?;
                Ok(outcome(path))
            })
            .map_err(|failure| failure.error)
            .unwrap();
        let content = std::fs::read_to_string(path).unwrap();
        assert!(!content.contains("private-hardware-id"));
        match format {
            ReportFormat::Csv => assert!(content.contains("'=fixture")),
            ReportFormat::Html => assert!(
                content.contains("Fixture &lt;GPU&gt;") && content.contains("default-src 'none'")
            ),
            ReportFormat::Json => assert!(content.contains("unchecked_sections")),
        }
    }
}

#[cfg(windows)]
#[test]
#[ignore = "opt-in local Windows read-only provider and timing check"]
fn windows_provider_smoke() {
    use crate::win_process_ffi::query_handle_times;
    use windows::Win32::System::Threading::GetCurrentProcess;
    let process = unsafe { GetCurrentProcess() };
    let ticks_before = query_handle_times(process.0).unwrap().1;
    let harness_start = Instant::now();
    let core = Arc::new(Core::new(None));
    core.run(Kind::SystemDiagnostics, true, Arc::new(|| {}), |ticket| {
        let start = Instant::now();
        let base = inventory::Base::load(ticket)?;
        eprintln!(
            "cold_inventory_ms={} timings={}",
            start.elapsed().as_millis(),
            serde_json::to_string(&base.timings).unwrap()
        );
        eprintln!("core_classes={:?}", inventory::core_classes().value);
        let dxgi_begin = Instant::now();
        let adapters = crate::gpu_fallback::query_dxgi_diagnostics();
        for adapter in &adapters {
            eprintln!(
                "dxgi={:?} dedicated_mib={:?} d3d11_level={:?} software={}",
                adapter.name, adapter.vram_total_mb, adapter.feature_level, adapter.is_software
            );
        }
        eprintln!("dxgi_ms={}", dxgi_begin.elapsed().as_millis());
        let firmware_started = Instant::now();
        let firmware = base.firmware(security::secure(base.boot, None, Availability::Unknown));
        eprintln!(
            "bios_projection_ms={} json={}",
            firmware_started.elapsed().as_millis(),
            serde_json::to_string(&firmware).unwrap()
        );
        let memory_started = Instant::now();
        let memory = base.firmware.as_ref().map(|f| {
            f.ram
                .iter()
                .map(|m| (m.bytes, m.kind, m.speed, m.configured))
                .collect::<Vec<_>>()
        });
        eprintln!(
            "memory_projection_ms={} modules={memory:?}",
            memory_started.elapsed().as_millis()
        );
        let started = Instant::now();
        let mut cached_fixture = Cache::default();
        cached_fixture
            .sections
            .insert(Area::Firmware, Arc::new(firmware));
        let bytes = serde_json::to_vec(cached_fixture.sections.get(&Area::Firmware).unwrap())
            .unwrap()
            .len();
        eprintln!(
            "cached_firmware_serialization_us={} ipc_bytes={bytes}",
            started.elapsed().as_micros()
        );
        for (section, name, elapsed) in {
            let start_storage = Instant::now();
            let storage = storage_health::collect(&base, ticket)?;
            let storage_time = start_storage.elapsed();
            let start_security = Instant::now();
            let security = security::collect(&base, ticket)?;
            let security_time = start_security.elapsed();
            let start_drivers = Instant::now();
            let (drivers, inventory) = drivers::collect(ticket)?;
            let drivers_time = start_drivers.elapsed();
            if let Some(id) = inventory
                .first_index()
                .and_then(|index| inventory.id(&inventory.revision, index))
            {
                let begin = Instant::now();
                let result = drivers::read_ids(id, ticket)?;
                let count = result.metrics.iter().filter(|m| m.value.is_some()).count();
                eprintln!(
                    "explicit_hardware_id_ms={} returned={count}",
                    begin.elapsed().as_millis()
                );
            }
            [
                (storage, "storage", storage_time),
                (security, "security", security_time),
                (drivers, "drivers", drivers_time),
            ]
        } {
            let json = serde_json::to_string(&section).unwrap();
            eprintln!(
                "{name}_ms={} ipc_bytes={} json={json}",
                elapsed.as_millis(),
                json.len()
            );
        }
        Ok(outcome(()))
    })
    .map_err(|failure| failure.error)
    .unwrap();
    let ticks = query_handle_times(process.0)
        .unwrap()
        .1
        .saturating_sub(ticks_before);
    let current = sysinfo::get_current_pid().unwrap();
    let mut sys = sysinfo::System::new();
    sys.refresh_processes(sysinfo::ProcessesToUpdate::Some(&[current]), false);
    eprintln!(
        "rust_test_harness_cpu_ms={} elapsed_ms={} working_set_bytes={:?}",
        ticks / 10_000,
        harness_start.elapsed().as_millis(),
        sys.process(current).map(sysinfo::Process::memory)
    );
}
