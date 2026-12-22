use super::*;
use crate::aurora_core::operations::Core;
use std::sync::Arc;

#[test]
fn synthetic_modes_export_sanitized_reports() {
    let core = Arc::new(Core::new(None));
    let directory = tempfile::tempdir().unwrap();
    let mut scans = Vec::new();
    for (mode, selected) in [
        (Mode::Quick, vec![]),
        (Mode::Full, vec![]),
        (Mode::Custom, vec![Check::Smart, Check::Events]),
        (Mode::Quick, vec![]),
    ] {
        let started = Instant::now();
        let scan = core
            .run(Kind::UnifiedDiagnostics, true, Arc::new(|| {}), |ticket| {
                let mut scan = Scan::new(ticket.id(), mode);
                let plan = check_registry::plan(mode, &selected, false).unwrap();
                execute(&mut scan, plan, ticket, |id, _| {
                    Ok(ResultData::new(
                        vec![rules::finding(
                            id,
                            "fixture",
                            Status::Healthy,
                            "Сводка fixture",
                            "2 объекта",
                            now(),
                            ("Фиксированные поля", "Тестовый набор", "Проверить источник"),
                        )],
                        false,
                    ))
                });
                Ok(Done::new(scan, Outcome::counts("fixture", 1, 0, None)))
            })
            .map_err(|f| f.error)
            .unwrap();
        eprintln!(
            "fixture_mode={mode:?} checks={} us={} ipc_bytes={}",
            scan.checks.len(),
            started.elapsed().as_micros(),
            serde_json::to_vec(&scan).unwrap().len()
        );
        assert_eq!(scan.incomplete(), 0);
        scans.push(scan);
    }
    let scan = &scans[1];
    for format in [ReportFormat::Json, ReportFormat::Csv, ReportFormat::Html] {
        let started = Instant::now();
        let file = core
            .run(Kind::UnifiedReport, true, Arc::new(|| {}), |ticket| {
                let path = reports::export_details(
                    directory.path(),
                    "system-diagnostics",
                    ticket,
                    format,
                    scan,
                    REPORT_COLUMNS,
                    &report_rows(scan),
                )?;
                Ok(Done::new(path, Outcome::counts("fixture", 1, 0, None)))
            })
            .map_err(|f| f.error)
            .unwrap();
        let contents = std::fs::read_to_string(file).unwrap();
        assert!(contents.contains("fixture"));
        assert!(!contents.contains("private.example"));
        eprintln!(
            "fixture_report={format:?} us={} bytes={}",
            started.elapsed().as_micros(),
            contents.len()
        );
    }
}

#[cfg(windows)]
#[test]
#[ignore = "opt-in read-only Windows providers"]
fn native_unified_sources() {
    use crate::win_process_ffi::query_handle_times;
    use windows::Win32::System::Threading::GetCurrentProcess;
    let process = unsafe { GetCurrentProcess() };
    let ticks = query_handle_times(process.0).unwrap().1;
    let start = Instant::now();
    let core = Arc::new(Core::new(None));
    core.run(Kind::UnifiedDiagnostics, true, Arc::new(|| {}), |ticket| {
        let start = Instant::now();
        let (groups, unavailable, capped) = crate::system_diagnostics::events::collect(ticket)?;
        eprintln!(
            "event_log_ms={} groups={} events={} unavailable={} capped={}",
            start.elapsed().as_millis(),
            groups.len(),
            groups.iter().map(|row| row.count).sum::<usize>(),
            unavailable,
            capped
        );
        assert!(unavailable < 4, "all Event Log channels unavailable");
        let start = Instant::now();
        let guard = crate::system_diagnostics::security::guard_only(ticket)?;
        eprintln!(
            "device_guard_ms={} status={:?}",
            start.elapsed().as_millis(),
            guard.status("device_guard")
        );
        let start = Instant::now();
        let network = crate::network_intelligence::diagnostic_signals(ticket, false)?;
        eprintln!(
            "local_network_ms={} signals={}",
            start.elapsed().as_millis(),
            network.len()
        );
        for row in network {
            assert!(!row.evidence.contains('\n'));
        }
        let start = Instant::now();
        let (count, faults, manual, partial) = crate::services_manager::diagnostic_counts(ticket)?;
        eprintln!(
            "scm_ms={} services={count} errors={faults} manual_stopped={manual} partial={partial}",
            start.elapsed().as_millis()
        );
        let start = Instant::now();
        let pnp = crate::system_diagnostics::providers::powershell(
            include_str!("pnp_quick.ps1"),
            ticket,
            5,
            None,
        )?;
        eprintln!(
            "pnp_ms={} status={:?} present={:?}",
            start.elapsed().as_millis(),
            pnp.status("pnp"),
            crate::system_diagnostics::providers::uint(pnp.first("pnp"), "Present")
        );
        Ok(Done::new((), Outcome::counts("native", 1, 0, None)))
    })
    .map_err(|f| f.error)
    .unwrap();
    let cpu_ms = query_handle_times(process.0)
        .unwrap()
        .1
        .saturating_sub(ticks)
        / 10_000;
    let id = sysinfo::get_current_pid().unwrap();
    let mut sys = sysinfo::System::new();
    sys.refresh_processes(sysinfo::ProcessesToUpdate::Some(&[id]), false);
    eprintln!(
        "native_total_ms={} rust_cpu_ms={cpu_ms} rust_working_set_bytes={:?}",
        start.elapsed().as_millis(),
        sys.process(id).map(sysinfo::Process::memory)
    );
}
