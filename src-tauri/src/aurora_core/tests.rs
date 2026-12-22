use super::{
    contracts::*,
    history::{Filter, History},
    operations::{Core, Done, validate_id},
    reports,
};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

fn wait(core: &Core, kind: Kind, status: Status) -> Operation {
    let stop = Instant::now() + Duration::from_secs(5);
    loop {
        if let Some(op) = core
            .list()
            .unwrap()
            .into_iter()
            .find(|op| op.kind == kind && op.status == status)
        {
            return op;
        }
        assert!(Instant::now() < stop, "operation did not reach {status:?}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn independent_jobs_conflict_only_with_their_kind_and_cancel_by_id() {
    let dir = tempfile::tempdir().unwrap();
    let core = Arc::new(Core::new(Some(dir.path().join("history.json"))));
    let (release_a, wait_a) = mpsc::channel();
    let (release_b, wait_b) = mpsc::channel();
    let storage = {
        let core = core.clone();
        std::thread::spawn(move || {
            core.run(Kind::StorageScan, true, Arc::new(|| {}), |ticket| {
                wait_a.recv_timeout(Duration::from_secs(8)).unwrap();
                ticket.freeze("Публикация")?;
                Ok(Done::new((), Outcome::counts("Готово", 1, 0, Some(5))))
            })
        })
    };
    let cleanup = {
        let core = core.clone();
        std::thread::spawn(move || {
            core.run(Kind::CleanupPreview, true, Arc::new(|| {}), |ticket| {
                wait_b.recv_timeout(Duration::from_secs(8)).unwrap();
                if ticket.cancelled() {
                    return Err(Error::cancelled("cleanup").into());
                }
                Ok(Done::new((), Outcome::counts("Готово", 0, 0, None)))
            })
        })
    };
    let storage_id = wait(&core, Kind::StorageScan, Status::Running).id;
    let preview = wait(&core, Kind::CleanupPreview, Status::Running);
    assert_ne!(storage_id, preview.id);
    let duplicate = core.run::<()>(Kind::StorageScan, true, Arc::new(|| {}), |_| {
        panic!("duplicate ran")
    });
    assert!(duplicate.is_err_and(|failure| failure.error.code == "operation_conflict"));
    let zip = {
        let core = core.clone();
        std::thread::spawn(move || {
            core.run::<()>(Kind::ZipCreate, true, Arc::new(|| {}), |_| {
                panic!("cancelled queue ran")
            })
        })
    };
    let queued = wait(&core, Kind::ZipCreate, Status::Queued);
    core.cancel(&queued.id, &|| {}).unwrap();
    assert!(
        zip.join()
            .unwrap()
            .is_err_and(|failure| failure.error.category == Category::Cancelled)
    );
    assert!(
        wait(&core, Kind::ZipCreate, Status::Cancelled)
            .started_at
            .is_none()
    );
    core.cancel(&preview.id, &|| {}).unwrap();
    assert!(
        wait(&core, Kind::CleanupPreview, Status::Cancelling)
            .started_at
            .is_some()
    );
    release_a.send(()).unwrap();
    release_b.send(()).unwrap();
    assert!(storage.join().unwrap().is_ok());
    assert!(
        cleanup
            .join()
            .unwrap()
            .is_err_and(|failure| failure.error.category == Category::Cancelled)
    );
    assert_eq!(
        wait(&core, Kind::StorageScan, Status::Completed).id,
        storage_id
    );
    assert!(core.cancel("bad", &|| {}).is_err());
    assert!(core.cancel("abcdef0123456789", &|| {}).is_err());
}

#[test]
fn history_filters_diagnostics_and_process_operations() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("history.json");
    let core = Arc::new(Core::new(Some(path.clone())));
    for kind in [Kind::SystemDiagnostics, Kind::ProcessRecording] {
        core.run(kind, true, Arc::new(|| {}), |_| {
            Ok(Done::new((), Outcome::counts("Fixture", 1, 0, None)))
        })
        .map_err(|failure| failure.error)
        .unwrap();
    }
    drop(core);
    let history = History::open(path).unwrap();
    for kind in [Kind::SystemDiagnostics, Kind::ProcessRecording] {
        let filtered = history
            .page(Filter {
                module: Some(kind.names().0.into()),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(filtered.total, 1);
        assert_eq!(filtered.items[0].kind, kind);
    }
}

#[test]
fn partial_and_failed_runs_persist_safe_summaries() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("history.json");
    let core = Arc::new(Core::new(Some(path.clone())));
    let run = core.run(Kind::StorageScan, true, Arc::new(|| {}), |_| {
        let mut done = Done::new((), Outcome::counts("Сводка", 3, 1, None));
        done.warnings.push("Часть файлов пропущена.".into());
        Ok(done)
    });
    assert!(run.is_ok());
    let partial = wait(&core, Kind::StorageScan, Status::CompletedWithWarnings);
    assert_eq!(partial.result.unwrap().processed, 3);
    let failed = core.run::<()>(Kind::ZipCreate, true, Arc::new(|| {}), |_| {
        Err(super::operations::Failure::legacy(
            Error::new(
                "archive_failed",
                Category::InternalError,
                "scripts",
                "Не удалось создать архив.",
            ),
            "secret=/user/raw.txt private_command".into(),
        ))
    });
    assert!(failed.is_err());
    drop(core);
    let raw = std::fs::read_to_string(&path).unwrap();
    assert!(!raw.contains("secret") && !raw.contains("private_command"));
    let history = History::open(path).unwrap();
    let failed = history
        .page(Filter {
            status: Some(Status::Failed),
            limit: Some(1),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(failed.total, 1);
    assert_eq!(
        failed.items[0].error.as_ref().unwrap().code,
        "archive_failed"
    );
    let page = history
        .page(Filter {
            module: Some("storage".into()),
            query: "накопителя".into(),
            limit: Some(1),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(page.items[0].id, partial.id);
    assert_eq!(
        history
            .page(Filter {
                offset: 1,
                limit: Some(1),
                ..Default::default()
            })
            .unwrap()
            .items
            .len(),
        1
    );
    assert!(
        history
            .page(Filter {
                limit: Some(0),
                ..Default::default()
            })
            .is_err()
    );
    assert!(
        history
            .page(Filter {
                from: Some(9),
                to: Some(1),
                ..Default::default()
            })
            .is_err()
    );
    assert!(
        history
            .page(Filter {
                from: Some(u64::MAX),
                ..Default::default()
            })
            .unwrap()
            .items
            .is_empty()
    );
}

#[test]
fn history_migrates_and_recovers_interrupted_without_destroying_newer_schema() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("history.json");
    let op = Operation {
        id: "abcd1234-abcd-01".into(),
        module: "settings".into(),
        kind: Kind::PollingChange,
        title: "Название".into(),
        status: Status::Running,
        created_at: now(),
        started_at: Some(now()),
        finished_at: None,
        progress: None,
        stage: "Работа".into(),
        can_cancel: true,
        result: None,
        error: None,
        warnings: vec![],
        rollback: RollbackState::InProgress,
    };
    let raw = serde_json::json!({"entries":[{"schema":0,"operation":op,"undo":Undo::PollingRate {before:1000,after:2000}}]});
    std::fs::write(&path, serde_json::to_vec(&raw).unwrap()).unwrap();
    let history = History::open(path.clone()).unwrap();
    let record = history.get(&op.id).unwrap();
    assert_eq!(record.schema, 1);
    assert_eq!(record.operation.status, Status::Interrupted);
    assert_eq!(record.operation.rollback, RollbackState::Conflict);
    assert!(!record.operation.can_cancel);
    assert!(matches!(
        record.undo,
        Some(Undo::PollingRate {
            before: 1000,
            after: 2000
        })
    ));
    drop(history);
    let newer = r#"{"version":900,"entries":[{"kind":"future"}]}"#;
    std::fs::write(&path, newer).unwrap();
    assert!(History::open(path.clone()).is_err_and(|error| error.code == "history_schema_newer"));
    assert_eq!(std::fs::read_to_string(path).unwrap(), newer);
}

#[test]
fn report_formats_do_not_overwrite_without_confirmation() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("history.json");
    let core = Arc::new(Core::new(Some(path)));
    assert!(
        core.run(Kind::CleanupPreview, true, Arc::new(|| {}), |_| {
            Ok(Done::new(
                (),
                Outcome::counts("Проверка <тега>", 2, 0, None),
            ))
        })
        .is_ok()
    );
    let op = wait(&core, Kind::CleanupPreview, Status::Completed);
    for format in [ReportFormat::Json, ReportFormat::Csv, ReportFormat::Html] {
        let path = reports::export(dir.path(), std::slice::from_ref(&op), format, false).unwrap();
        let contents = std::fs::read_to_string(path).unwrap();
        assert!(contents.contains("AURORA") || contents.contains("aurora_version"));
        assert!(
            reports::export(dir.path(), std::slice::from_ref(&op), format, false)
                .is_err_and(|error| error.code == "destination_exists")
        );
        if matches!(format, ReportFormat::Html) {
            assert!(contents.contains("&lt;тега&gt;"));
        }
    }
    assert!(validate_id("../../../malicious").is_err());
    assert!(reports::export(dir.path(), &[], ReportFormat::Json, false).is_err());
}

#[test]
fn automatic_reports_are_filtered_redacted_and_bounded() {
    let dir = tempfile::tempdir().unwrap();
    let history_path = dir.path().join("history.json");
    let persisted = serde_json::json!({"directory": dir.path(), "format": "json"});
    let legacy: AutoExport = serde_json::from_value(persisted).unwrap();
    assert_eq!((legacy.max_files, legacy.max_total_mib), (100, 64));
    assert!(legacy.accepts(Kind::NetworkDns));

    let config = AutoExport {
        kinds: Some(vec![Kind::ToolboxHash]),
        max_files: 3,
        max_total_mib: 1,
        directory_identity: Some(
            reports::local_directory(dir.path())
                .unwrap()
                .identity()
                .unwrap(),
        ),
        ..legacy
    };
    let core = Arc::new(Core::new(Some(history_path.clone())));
    let history = core.history().unwrap();
    history.preferences(30, Some(config.clone())).unwrap();
    history.update_preferences(Some(60), None).unwrap();
    assert!(history.auto_export().unwrap().accepts(Kind::ToolboxHash));
    assert_eq!(history.page(Filter::default()).unwrap().retention_days, 60);
    assert!(
        core.run(Kind::NetworkDns, true, Arc::new(|| {}), |_| {
            Ok(Done::new(
                (),
                Outcome::counts("dns.example.test", 1, 0, None),
            ))
        })
        .is_ok()
    );
    assert!(
        history
            .page(Filter::default())
            .unwrap()
            .last_auto_export
            .is_none()
    );

    assert!(
        core.run(Kind::ToolboxHash, true, Arc::new(|| {}), |_| {
            Ok(Done::new(
                (),
                Outcome::counts("secret-password-or-file", 8, 1, Some(499_222)),
            ))
        })
        .is_ok()
    );
    let last = history
        .page(Filter::default())
        .unwrap()
        .last_auto_export
        .unwrap();
    assert!(last.error.is_none());
    let json = std::fs::read_to_string(last.path.unwrap()).unwrap();
    assert!(!json.contains("secret-password-or-file"));
    assert!(!json.contains("499222"));
    assert!(json.contains("\"processed\": 8"));

    let mut op = core
        .list()
        .unwrap()
        .into_iter()
        .find(|op| op.kind == Kind::ToolboxHash)
        .unwrap();
    op.title = "SECRET_FIXTURE".into();
    op.stage = "SECRET_FIXTURE".into();
    op.warnings = vec!["SECRET_FIXTURE".into()];
    op.error = Some(Error::invalid("SECRET_FIXTURE", "SECRET_FIXTURE"));
    for format in [ReportFormat::Csv, ReportFormat::Html] {
        let output = reports::export_automatic(
            &AutoExport {
                format,
                ..config.clone()
            },
            &op,
        )
        .unwrap();
        assert!(
            !std::fs::read_to_string(output)
                .unwrap()
                .contains("SECRET_FIXTURE")
        );
    }
    op.id = "f00d".into();
    assert_eq!(
        reports::export_automatic(&config, &op).unwrap_err().code,
        "auto_export_quota"
    );
    assert_eq!(
        reports::export_automatic(
            &AutoExport {
                max_files: 0,
                ..config.clone()
            },
            &op
        )
        .unwrap_err()
        .code,
        "invalid_input"
    );
    let other = tempfile::tempdir().unwrap();
    assert_eq!(
        reports::export_automatic(
            &AutoExport {
                directory: other.path().to_path_buf(),
                ..config.clone()
            },
            &op
        )
        .unwrap_err()
        .code,
        "report_directory_changed"
    );
    assert_eq!(std::fs::read_dir(other.path()).unwrap().count(), 0);
    let excess = dir.path().join("aurora-auto-ffff.json");
    std::fs::File::create(&excess)
        .unwrap()
        .set_len(1024 * 1024)
        .unwrap();
    assert_eq!(
        reports::export_automatic(
            &AutoExport {
                max_files: 10,
                ..config.clone()
            },
            &op
        )
        .unwrap_err()
        .code,
        "auto_export_quota"
    );
    let missing = dir.path().join("missing");
    assert!(
        reports::export_automatic(
            &AutoExport {
                directory: missing,
                ..config
            },
            &op
        )
        .is_err()
    );
    drop(core);
    let reopened = History::open(history_path).unwrap();
    assert!(
        reopened
            .page(Filter::default())
            .unwrap()
            .last_auto_export
            .unwrap()
            .path
            .is_some()
    );
}

#[test]
fn corrupt_history_is_preserved_and_new_history_has_no_automatic_export() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("history.json");
    std::fs::write(&path, b"corrupt fixture").unwrap();
    let history = History::open(path).unwrap();
    assert!(history.page(Filter::default()).unwrap().notice.is_some());
    assert!(history.auto_export().is_none());
    let backup = std::fs::read_dir(dir.path())
        .unwrap()
        .flatten()
        .find(|entry| entry.file_name().to_string_lossy().contains("corrupt-"))
        .unwrap();
    assert_eq!(std::fs::read(backup.path()).unwrap(), b"corrupt fixture");
}

#[test]
fn history_retries_busy_profile_and_preserves_future_schema() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("history.json");
    let first = Core::new(Some(path.clone()));
    let second = Core::new(Some(path.clone()));
    let base = Instant::now();
    assert!(first.history().is_ok());
    assert_eq!(
        second.history_at(base).err().unwrap().code,
        "history_profile_busy"
    );
    drop(first);
    assert_eq!(
        second
            .history_at(base + Duration::from_millis(249))
            .err()
            .unwrap()
            .code,
        "history_profile_busy"
    );
    assert!(second.history_at(base + Duration::from_millis(250)).is_ok());
    drop(second);
    std::fs::write(&path, br#"{"version":999}"#).unwrap();
    let future = Core::new(Some(path.clone()));
    assert_eq!(
        future.history_at(base).err().unwrap().code,
        "history_schema_newer"
    );
    assert_eq!(
        future
            .history_at(base + Duration::from_secs(1))
            .err()
            .unwrap()
            .code,
        "history_schema_newer"
    );
    assert_eq!(std::fs::read(&path).unwrap(), br#"{"version":999}"#);
}

#[test]
fn accepted_cancellation_at_completion_records_partial_only_when_work_exists() {
    let dir = tempfile::tempdir().unwrap();
    let core = Arc::new(Core::new(Some(dir.path().join("history.json"))));
    for processed in [0, 3] {
        let result = core.run(Kind::StorageScan, true, Arc::new(|| {}), |ticket| {
            ticket.request_cancel()?;
            Ok(Done::new(
                (),
                Outcome::counts("fixture", processed, 0, None),
            ))
        });
        assert_eq!(result.is_ok(), processed > 0);
    }
    let recent = core.list().unwrap();
    assert_eq!(recent.len(), 2);
    assert_eq!(recent[0].status, Status::CompletedWithWarnings);
    assert_eq!(recent[0].result.as_ref().unwrap().processed, 3);
    assert_eq!(recent[1].status, Status::Cancelled);
    for op in recent {
        assert_eq!(
            core.history()
                .unwrap()
                .get(&op.id)
                .unwrap()
                .operation
                .status,
            op.status
        );
    }
}

#[test]
fn operation_exposes_history_failure_without_overwriting_primary_failure() {
    let dir = tempfile::tempdir().unwrap();
    let blocked = dir.path().join("file");
    std::fs::write(&blocked, b"fixture").unwrap();
    let core = Arc::new(Core::new(Some(blocked.join("history.json"))));
    let result = core.run::<()>(Kind::StorageScan, true, Arc::new(|| {}), |_| {
        Err(Error::new(
            "fixture_failure",
            Category::InternalError,
            "storage",
            "Основная ошибка.",
        )
        .into())
    });
    assert_eq!(result.err().unwrap().error.code, "fixture_failure");
    let shown = core.list().unwrap();
    assert_eq!(shown.len(), 1);
    assert_eq!(shown[0].status, Status::Failed);
    assert!(
        shown[0]
            .warnings
            .iter()
            .any(|warning| warning.contains("Итог не сохранён"))
    );
    assert_eq!(std::fs::read(blocked).unwrap(), b"fixture");
}
