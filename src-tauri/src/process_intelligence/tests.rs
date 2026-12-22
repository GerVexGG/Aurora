use super::background_load::{analyze, compare, series};
use super::history::{Counters, Frame, History, Identity, Sample, SystemSample};
use super::recording::{Active, Completion, Library, Progress, Scope};
use crate::process_io::Status;
use std::collections::HashSet;
use std::sync::{Arc, atomic::AtomicBool};
use std::time::Instant;

fn identity(pid: u32, tick_offset: u64) -> Identity {
    Identity {
        pid,
        creation_filetime: 116_444_736_000_000_000 + tick_offset,
    }
}

fn row(id: Identity, cpu: u64, ram: u64, bytes: u64) -> Sample {
    Sample {
        id,
        name: "Synthetic".into(),
        parent: None,
        state: "Активен".into(),
        values: Counters {
            execution_ticks: Some(cpu),
            working_set: Some(ram),
            read_total: Some(bytes),
            write_total: Some(0),
            ..Default::default()
        },
        io_status: Status::Ready,
    }
}

fn frame(at: u64, rows: Vec<Sample>) -> Frame {
    Frame {
        mono_ms: at,
        at: 1_000 + at,
        logical_cpus: 4,
        system: SystemSample::default(),
        expected: rows.len(),
        rows,
        unavailable: 0,
        unverified_pids: Vec::new(),
        omitted: 0,
        fixed_scope: false,
    }
}

#[test]
fn series_respects_identity_resets_and_irregular_durations() {
    let a = identity(12, 100);
    let b = identity(12, 200);
    let a_frames = [
        frame(0, vec![row(a, 0, 100, 0)]),
        frame(1_000, vec![row(a, 10_000_000, 400, 100)]),
        frame(4_000, vec![row(a, 10_000_000, 200, 400)]),
        frame(5_000, vec![row(b, 100, 200, 10)]),
        frame(12_000, vec![row(b, 200, 200, 5)]),
        frame(13_000, vec![row(b, 10, 200, 20)]),
    ];
    let refs = a_frames.iter().collect::<Vec<_>>();
    let a_result = series(&refs, a);
    assert_eq!(a_result.cpu.average, Some(6.25));
    assert_eq!(a_result.cpu.min, Some(0.0));
    assert_eq!(a_result.cpu.covered_ms, 4000);
    assert_eq!(a_result.working_set.average, Some(325.0));
    assert!(a_result.points[4].gap);
    let b_result = series(&refs, b);
    assert_eq!(b_result.cpu.samples, 0);
    assert_eq!(b_result.read_rate.current, Some(15.0));
    let entries = analyze(&refs);
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[0].missing_since, Some(6000));
    assert_eq!(entries[0].exit_at, None);
    assert_eq!(entries[1].first_seen, 6000);
}

#[test]
fn group_requires_matching_identity_and_joint_coverage() {
    let a = identity(12, 100);
    let b = identity(13, 100);
    let unrelated = identity(13, 201);
    let frames = [
        frame(0, vec![row(a, 0, 100, 0), row(b, 0, 200, 0)]),
        frame(
            1_000,
            vec![row(a, 10_000_000, 100, 12), row(b, 20_000_000, 200, 13)],
        ),
        frame(
            2_000,
            vec![row(a, 20_000_000, 100, 100), row(unrelated, 0, 500, 300)],
        ),
    ];
    let refs = frames.iter().collect::<Vec<_>>();
    let result = compare(&refs, &HashSet::from([a, b]));
    assert_eq!(result.cpu_average, Some(75.0));
    assert_eq!(result.cpu_seconds, Some(3.0));
    assert_eq!(result.io_bytes, Some(25));
    assert_eq!(result.ram_average, Some(300.0));
    assert_eq!(result.cpu_covered_ms, 1000);
}

#[test]
fn buffers_evict_whole_frames_under_pressure() {
    let mut store = History::default();
    let rows = (1..=512)
        .map(|p| row(identity(p, 100), 0, 1, 0))
        .collect::<Vec<_>>();
    for step in 0..=500 {
        store.push(Arc::new(frame(step * 1500, rows.clone())), true);
    }
    assert_eq!(store.samples(), 245_760);
    assert_eq!(store.frames.len(), 480);
    assert_eq!(store.dropped, 21);
    store.prune(900_000);
    assert!(store.frames.is_empty());
    assert_eq!(store.samples(), 0);
}

#[test]
fn stopping_saves_partial_after_reopen_and_corrupt_body_is_rejected() {
    let mut active = Active {
        origin: Instant::now(),
        cancelled: Arc::new(AtomicBool::new(false)),
        scope: Scope::All,
        targets: None,
        history: History::default(),
        progress: Progress {
            id: "01234567-abcd".into(),
            started_at: crate::aurora_core::contracts::now(),
            duration_ms: 10_000,
            samples: 0,
            missing: 0,
            frames: 0,
            stopping: false,
        },
    };
    let mut first = frame(0, vec![row(identity(12, 100), 0, 10, 2)]);
    first.unavailable = 1;
    active.push(&Arc::new(first));
    active.progress.stopping = true;
    active.push(&Arc::new(frame(1500, vec![])));
    let (meta, data) = active.finish(2000, true);
    assert!(matches!(meta.status, Completion::StoppedPartial));
    let dir = tempfile::tempdir().unwrap();
    let storage = Library::open(dir.path().to_path_buf()).unwrap();
    storage.save(&meta, &data).unwrap();
    drop(storage);
    let storage = Library::open(dir.path().to_path_buf()).unwrap();
    assert_eq!(storage.list().unwrap().records.len(), 1);
    assert_eq!(storage.read(&meta.id).unwrap().len(), 1);
    let path = dir.path().join(format!("{}.jsonl", meta.id));
    use std::io::Write;
    std::fs::OpenOptions::new()
        .append(true)
        .open(path)
        .unwrap()
        .write_all(b"broken\n")
        .unwrap();
    assert!(storage.read(&meta.id).is_err());
    storage.remove(&meta.id).unwrap();
    assert!(storage.list().unwrap().records.is_empty());
}

#[test]
fn loaded_group_coverage_does_not_count_a_remaining_subset() {
    let a = identity(12, 100);
    let b = identity(13, 100);
    let mut frames = [
        frame(0, vec![row(a, 0, 100, 0), row(b, 0, 200, 0)]),
        frame(1_000, vec![row(a, 10_000_000, 100, 12)]),
        frame(2_000, vec![row(a, 20_000_000, 100, 24)]),
    ];
    for reading in &mut frames {
        reading.fixed_scope = true;
        reading.expected = 2;
    }
    let refs = frames.iter().collect::<Vec<_>>();
    let result = compare(&refs, &HashSet::new());
    assert_eq!(result.cpu_average, None);
    assert_eq!(result.ram_peak, Some(300));
    assert_eq!(result.io_bytes, None);
}

#[test]
fn cancelled_observation_does_not_accept_samples() {
    let mut active = Active {
        origin: Instant::now(),
        cancelled: Arc::new(AtomicBool::new(true)),
        scope: Scope::All,
        targets: None,
        history: History::default(),
        progress: Progress {
            id: "01234567-abcd".into(),
            started_at: 1000,
            duration_ms: 10_000,
            samples: 0,
            missing: 0,
            frames: 0,
            stopping: false,
        },
    };
    active.push(&Arc::new(frame(0, vec![row(identity(12, 100), 0, 10, 2)])));
    assert_eq!(active.progress.frames, 0);
    assert!(active.history.frames.is_empty());
}

#[test]
fn report_manager_writes_all_formats_with_safe_values() {
    use crate::aurora_core::{
        contracts::{Error, Kind, Outcome, ReportFormat},
        operations::{Core, Done},
        reports,
    };
    let temp = tempfile::tempdir().unwrap();
    let core = Arc::new(Core::new(Some(temp.path().join("core-history.json"))));
    for format in [ReportFormat::Json, ReportFormat::Csv, ReportFormat::Html] {
        let path = core
            .run(Kind::ProcessExport, true, Arc::new(|| {}), |ticket| {
                let path = reports::export_stream(
                    temp.path(),
                    "measurements-qa",
                    "AURORA",
                    ticket,
                    format,
                    &["Process"],
                    |writer, render| {
                        if matches!(format, ReportFormat::Json) {
                            writer
                                .write_all(br#"{"name":"Synthetic"}"#)
                                .map_err(|e| Error::io("test", &e))
                        } else {
                            render(writer, &["=2 <b>".into()])
                        }
                    },
                )?;
                Ok(Done::new(path, Outcome::counts("Report", 1, 0, None)))
            })
            .unwrap_or_else(|e| panic!("{}", e.error.message));
        let content = std::fs::read_to_string(path).unwrap();
        match format {
            ReportFormat::Json => assert_eq!(
                serde_json::from_str::<serde_json::Value>(&content).unwrap()["frames"][0]["name"],
                "Synthetic"
            ),
            ReportFormat::Csv => assert!(content.contains("'=2 <b>")),
            ReportFormat::Html => {
                assert!(content.contains("=2 &lt;b&gt;") && content.contains("default-src 'none'"))
            }
        }
    }
}

#[test]
fn diagnostics_require_continuity_for_sustained_load_and_short_spikes() {
    use super::{background_load::Metrics, diagnostics::Behavior};
    let mut behavior = Behavior::default();
    for (at, cpu) in [
        (0, Some(0.0)),
        (1500, Some(40.0)),
        (3000, Some(0.0)),
        (4500, None),
    ] {
        behavior.observe(
            at,
            1500,
            Metrics {
                cpu,
                ..Default::default()
            },
        );
    }
    for tick in 1..=20 {
        behavior.observe(
            4500 + tick * 1500,
            1500,
            Metrics {
                cpu: Some(23.0),
                read_rate: Some(10_485_760.0),
                write_rate: Some(0.0),
                ..Default::default()
            },
        );
    }
    let report = behavior.finish(34_500, 33_000, 1);
    assert!(
        report
            .iter()
            .any(|finding| finding.kind == "sustained_cpu" && finding.duration_ms == 30_000)
    );
    assert!(
        report
            .iter()
            .any(|finding| finding.kind == "cpu_spikes" && finding.evidence == 1.0)
    );
    assert!(report.iter().any(|finding| finding.kind == "io_activity"));
}
