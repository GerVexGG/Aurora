use super::*;

type Raw = (u32, String);
const VALUE: (u32, &str) = (2, r#""%LOCALAPPDATA%\Моя программа\пример.exe" --quiet"#);

#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct Registry {
    active: Option<Raw>,
    current: Option<Raw>,
    legacy: Option<Raw>,
    approved: bool,
}

fn value() -> Raw {
    (VALUE.0, VALUE.1.to_owned())
}

impl Registry {
    fn toggle(&mut self, enable: bool, fail: Option<RunStep>) -> Result<(), &'static str> {
        let plan = plan_run(
            self.active.as_ref(),
            self.current.as_ref(),
            self.legacy.as_ref(),
            enable,
            |value| value.1 == VALUE.1,
        )?;
        let mut pending = self.clone();
        plan.apply(|step| {
            if fail == Some(step) {
                return Err("injected failure");
            }
            match step {
                RunStep::WriteActive => {
                    pending.active = pending.current.clone().or_else(|| pending.legacy.clone())
                }
                RunStep::Approve => pending.approved = true,
                RunStep::RetireCopies => {
                    pending.current = None;
                    pending.legacy = None;
                }
                RunStep::SaveCopy => pending.current = pending.active.clone(),
                RunStep::RemoveActive => pending.active = None,
            }
            Ok(())
        })?;
        *self = pending;
        Ok(())
    }
}

#[test]
fn run_completes_twenty_cycles_through_restarts_and_repeated_requests() {
    let expected = Registry {
        active: Some(value()),
        approved: true,
        ..Registry::default()
    };
    let mut store = expected.clone();
    let profile = tempfile::tempdir().unwrap();
    let file = profile.path().join("synthetic-registry.json");
    for _ in 0..20 {
        store.toggle(false, None).unwrap();
        store.toggle(false, Some(RunStep::SaveCopy)).unwrap();
        assert_eq!(
            (
                store.active.clone(),
                store.current.clone(),
                store.legacy.clone()
            ),
            (None, Some(value()), None)
        );
        std::fs::write(&file, serde_json::to_vec(&store).unwrap()).unwrap();
        let bytes = std::fs::read(&file).unwrap();
        let persisted: Registry = serde_json::from_slice(&bytes).unwrap();
        store = persisted;
        store.toggle(true, None).unwrap();
        store.toggle(true, Some(RunStep::WriteActive)).unwrap();
        assert_eq!(store, expected);
    }
}

#[test]
fn run_reads_legacy_and_reuses_identical_copies_without_overwriting() {
    let mut state = Registry {
        legacy: Some(value()),
        ..Registry::default()
    };
    state.toggle(true, None).unwrap();
    assert_eq!(
        (state.active.clone(), state.legacy.clone()),
        (Some(value()), None)
    );
    state.approved = false;
    state.current = Some(value());
    state.legacy = Some(value());
    state.toggle(true, None).unwrap();
    assert_eq!(
        (state.approved, state.current.clone(), state.legacy.clone()),
        (true, None, None)
    );
    state.current = Some(value());
    state.toggle(false, Some(RunStep::SaveCopy)).unwrap();
    assert_eq!(
        (state.active.clone(), state.current.clone()),
        (None, Some(value()))
    );
}

#[test]
fn run_keeps_conflicting_or_externally_changed_values_and_aborts_on_failures() {
    let mut state = Registry {
        active: Some(value()),
        legacy: Some((1, VALUE.1.to_owned())),
        ..Registry::default()
    };
    let original = state.clone();
    assert!(state.toggle(false, None).is_err());
    assert!(state.toggle(true, None).is_err());
    assert_eq!(state, original);
    state.legacy = None;
    state.active = Some((2, "external changes".into()));
    let original = state.clone();
    assert!(state.toggle(false, None).is_err());
    assert_eq!(state, original);
    state.active = Some(value());
    let original = state.clone();
    assert!(state.toggle(false, Some(RunStep::SaveCopy)).is_err());
    assert!(state.toggle(false, Some(RunStep::RemoveActive)).is_err());
    assert_eq!(state, original);
    state.toggle(false, None).unwrap();
    let disabled = state.clone();
    for step in [
        RunStep::WriteActive,
        RunStep::Approve,
        RunStep::RetireCopies,
    ] {
        assert!(state.toggle(true, Some(step)).is_err());
        assert_eq!(state, disabled);
    }
}

#[test]
fn simultaneous_run_requests_share_one_serialized_snapshot() {
    let registry = std::sync::Arc::new(Mutex::new(Registry {
        active: Some(value()),
        ..Registry::default()
    }));
    let start = std::sync::Barrier::new(2);
    std::thread::scope(|scope| {
        for _ in 0..2 {
            let registry = registry.clone();
            let start = &start;
            scope.spawn(move || {
                start.wait();
                registry.lock().unwrap().toggle(false, None).unwrap();
            });
        }
    });
    let state = registry.lock().unwrap();
    assert_eq!(
        (
            state.active.clone(),
            state.current.clone(),
            state.legacy.clone()
        ),
        (None, Some(value()), None)
    );
}

#[test]
fn unicode_paths_and_disabled_links_keep_target_arguments_and_icon_separate() {
    let command = r#""C:\Примеры\.exe text\Демо.exe" /quiet "C:\arg.exe""#;
    assert_eq!(
        crate::extract_clean_path(command),
        r"C:\Примеры\.exe text\Демо.exe"
    );
    assert_eq!(
        crate::extract_clean_path(r"%SystemRoot%\Под папка\Демо.exe /quiet"),
        format!(
            r"{}\Под папка\Демо.exe",
            std::env::var("SystemRoot").unwrap()
        )
    );
    assert_eq!(
        crate::extract_clean_path(r"С:\Примеры\Демо.lnk --data filename.exe"),
        r"С:\Примеры\Демо.lnk"
    );
    let mut bytes = vec![0; 76];
    bytes[20] = 0xE8;
    let target = r"C:\Примеры\Демо.exe";
    let icon = r"C:\Примеры\Значок.ico";
    for field in [target, "--quiet", icon] {
        let wide: Vec<_> = field.encode_utf16().collect();
        bytes.extend((wide.len() as u16).to_le_bytes());
        bytes.extend(wide.into_iter().flat_map(u16::to_le_bytes));
    }
    assert_eq!(link_string(&bytes, 8).as_deref(), Some(target));
    assert_eq!(link_string(&bytes, 64).as_deref(), Some(icon));
    assert_eq!(link_string(&bytes[..bytes.len() - 1], 64), None);
    assert!(is_shortcut(Path::new("Тест.LNK.disabled")));
    assert!(!is_shortcut(Path::new("Тест.lnk.exe")));
}

#[test]
fn icon_cache_deduplicates_and_stays_bounded_and_missing_file_has_no_icon() {
    let mut cache = VisualCache::default();
    let source = |index| IconSource {
        path: PathBuf::from("sample"),
        index,
        len: 0,
        modified: SystemTime::UNIX_EPOCH,
    };
    cache.load(source(0), Visual::default);
    cache.load(source(0), || panic!("must use cached value"));
    for index in 1..=CACHE_SIZE as i32 {
        cache.load(source(index), Visual::default);
    }
    assert_eq!(cache.entries.len(), CACHE_SIZE);
    assert!(!cache.entries.contains_key(&source(0)));
    let missing = tempfile::tempdir().unwrap().path().join("absent.exe");
    assert!(load_icon(&mut cache, &missing, 0).icon.is_none());
}

#[cfg(windows)]
#[test]
#[ignore = "uses an explicitly named local PE fixture, reads resources only"]
fn disabled_executable_icon_is_read_without_launching() {
    let source = std::env::var_os("AURORA_STARTUP_ICON_FIXTURE").unwrap();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Моё приложение.exe.disabled");
    std::fs::copy(source, &path).unwrap();
    let item = crate::StartupItem {
        id: "fixture".into(),
        name: "Моё приложение".into(),
        command: path.to_string_lossy().into(),
        clean_path: path.to_string_lossy().into(),
        location: "fixture".into(),
        enabled: false,
        file_exists: true,
        phantom: false,
    };
    let info = visual(&item, &mut VisualCache::default());
    assert!(info.icon.is_some());
    let custom = dir.path().join("Другой значок.ico");
    let mut ico = vec![0, 0, 1, 0, 1, 0, 1, 1, 0, 0, 1, 0, 32, 0];
    let image = crate::encode_rgba_png_base64(1, 1, &[40, 140, 200, 255]).unwrap();
    use base64::{Engine, engine::general_purpose::STANDARD};
    let png = STANDARD.decode(image).unwrap();
    ico.extend((png.len() as u32).to_le_bytes());
    ico.extend(22u32.to_le_bytes());
    ico.extend(png);
    std::fs::write(&custom, ico).unwrap();
    let link = dir.path().join("Включаемый ярлык.lnk.disabled");
    let mut bytes = vec![0; 76];
    bytes[..20].copy_from_slice(&[
        0x4c, 0, 0, 0, 1, 0x14, 2, 0, 0, 0, 0, 0, 0xc0, 0, 0, 0, 0, 0, 0, 0x46,
    ]);
    bytes[20] = 0xe8;
    for field in [
        path.file_name().unwrap().to_str().unwrap(),
        "--quiet",
        custom.file_name().unwrap().to_str().unwrap(),
    ] {
        let units: Vec<_> = field.encode_utf16().collect();
        bytes.extend((units.len() as u16).to_le_bytes());
        bytes.extend(units.into_iter().flat_map(u16::to_le_bytes));
    }
    std::fs::write(&link, bytes).unwrap();
    let mut cache = VisualCache::default();
    let expected = load_icon(&mut cache, &custom, 0)
        .icon
        .expect("fixture ICO should be readable");
    let mut shortcut = item;
    shortcut.command = link.to_string_lossy().into_owned();
    let actual = visual(&shortcut, &mut cache);
    assert_eq!(actual.icon.as_deref(), Some(expected.as_str()));
    assert_ne!(actual.icon, info.icon);
}
