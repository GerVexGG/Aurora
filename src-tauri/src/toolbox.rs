use crate::aurora_core::{
    self, CoreState,
    contracts::{Category, Error, Kind, Outcome, now},
    operations::Done,
    reports,
};
use serde::{Deserialize, Serialize};
use std::{io::Write, path::PathBuf, sync::Mutex, time::Instant};
use tauri::{AppHandle, State};

const SOURCE: &str = "toolbox";
const TEXT_LIMIT: usize = 2 * 1024 * 1024;
#[derive(Default)]
pub(crate) struct Toolbox(Mutex<Option<(PathBuf, Instant)>>);

fn invalid(text: &str) -> Error {
    Error::invalid(SOURCE, text)
}

fn require_local(path: &std::path::Path) -> Result<(), Error> {
    #[cfg(windows)]
    {
        use std::path::{Component, Prefix};
        use windows::{Win32::Storage::FileSystem::GetDriveTypeW, core::PCWSTR};
        if path.is_absolute()
            && let Some(Component::Prefix(prefix)) = path.components().next()
            && let Prefix::Disk(letter) | Prefix::VerbatimDisk(letter) = prefix.kind()
        {
            let root = [u16::from(letter), u16::from(b':'), u16::from(b'\\'), 0];
            if matches!(
                unsafe { GetDriveTypeW(PCWSTR(root.as_ptr())) },
                2 | 3 | 5 | 6
            ) {
                return Ok(());
            }
        }
    }
    #[cfg(not(windows))]
    if path.is_absolute() {
        return Ok(());
    }
    Err(invalid("Выберите путь на локальном диске."))
}

#[derive(Clone, Copy, Deserialize)]
pub(crate) enum Correction {
    L,
    M,
    Q,
    H,
}
#[derive(Serialize)]
pub(crate) struct Matrix {
    width: usize,
    dark: Vec<bool>,
}

fn matrix(text: &str, correction: Correction) -> Result<Matrix, Error> {
    use qrcode::{EcLevel, QrCode, Version, bits::Bits, types::Color};
    if text.is_empty() || text.len() > 2953 {
        return Err(invalid(
            "Укажите от 1 до 2953 байт UTF‑8. Вместимость зависит от коррекции ошибок.",
        ));
    }
    let level = match correction {
        Correction::L => EcLevel::L,
        Correction::M => EcLevel::M,
        Correction::Q => EcLevel::Q,
        Correction::H => EcLevel::H,
    };
    for version in 1..=40 {
        let mut bits = Bits::new(Version::Normal(version));
        if !text.is_ascii() && bits.push_eci_designator(26).is_err() {
            continue;
        }
        if bits.push_byte_data(text.as_bytes()).is_err() || bits.push_terminator(level).is_err() {
            continue;
        }
        if let Ok(code) = QrCode::with_bits(bits, level) {
            let width = code.width();
            return Ok(Matrix {
                width,
                dark: code
                    .to_colors()
                    .into_iter()
                    .map(|c| c == Color::Dark)
                    .collect(),
            });
        }
    }
    Err(invalid(
        "Данные не помещаются в QR-код с выбранной коррекцией.",
    ))
}

#[tauri::command]
pub(crate) async fn toolbox_qr(text: String, correction: Correction) -> Result<Matrix, Error> {
    aurora_core::background(move || matrix(&text, correction)).await
}

#[derive(Serialize)]
pub(crate) struct Difference {
    exact: bool,
    equivalent: Option<bool>,
    diff: crate::storage_intelligence::text_diff::TextResult,
}

#[tauri::command]
pub(crate) async fn toolbox_text_diff(
    left: String,
    right: String,
    options: crate::storage_intelligence::text_diff::Options,
) -> Result<Difference, Error> {
    static ACTIVE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    if left.len() > TEXT_LIMIT || right.len() > TEXT_LIMIT {
        return Err(invalid("Лимит текста для сравнения — 2 МиБ на сторону."));
    }
    aurora_core::background(move || {
        let _guard = ACTIVE.try_lock().map_err(|_| {
            Error::new(
                "diff_busy",
                Category::ResourceBusy,
                SOURCE,
                "Дождитесь текущего сравнения.",
            )
        })?;
        let exact = left == right;
        let diff = crate::storage_intelligence::text_diff::compare_with(
            left.as_bytes(),
            right.as_bytes(),
            options,
            || Ok(()),
        )?;
        let equivalent = if exact {
            Some(true)
        } else if diff.approximate {
            None
        } else {
            Some(diff.added == 0 && diff.removed == 0)
        };
        Ok(Difference {
            exact,
            equivalent,
            diff,
        })
    })
    .await
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Export {
    Json,
    Text,
    Binary,
    Svg,
    Png,
}
#[tauri::command]
pub(crate) async fn toolbox_export(
    directory: PathBuf,
    kind: Export,
    encoded: String,
) -> Result<PathBuf, Error> {
    if encoded.len() > (8 * 1024 * 1024_usize).div_ceil(3) * 4 {
        return Err(invalid("Результат превышает лимит экспорта 8 МиБ."));
    }
    aurora_core::background(move || {
        use base64::{Engine, engine::general_purpose::STANDARD};
        let bytes = STANDARD
            .decode(encoded)
            .map_err(|_| invalid("Некорректный формат передачи файла."))?;
        if bytes.len() > 8 * 1024 * 1024 {
            return Err(invalid("Результат превышает 8 МиБ."));
        }
        save_local(&directory, kind, &bytes)
    })
    .await
}

fn save_local(directory: &std::path::Path, kind: Export, bytes: &[u8]) -> Result<PathBuf, Error> {
    require_local(directory)?;
    let folder = reports::local_directory(directory)?;
    let ext = match kind {
        Export::Json => "json",
        Export::Text => "txt",
        Export::Binary => "bin",
        Export::Svg => "svg",
        Export::Png => "png",
    };
    let suffix = crate::drop_server::generate_secure_token()
        .map_err(|_| invalid("Не удалось выбрать имя для экспорта."))?;
    let name = format!("aurora-toolbox-{}-{suffix}.{ext}", now());
    let mut stage = folder.stage().map_err(|e| Error::io(SOURCE, &e))?;
    stage
        .file_mut()
        .write_all(bytes)
        .and_then(|()| stage.file_mut().sync_all())
        .map_err(|e| Error::io(SOURCE, &e))?;
    stage
        .publish(std::ffi::OsStr::new(&name))
        .map_err(|e| Error::io(SOURCE, &e))
}

#[tauri::command]
pub(crate) async fn toolbox_hash_pick(
    app: AppHandle,
    state: State<'_, Toolbox>,
) -> Result<Option<String>, Error> {
    let files =
        crate::archive::pick_files_with_title(app, "Выберите один файл для вычисления хеша")
            .await
            .map_err(|_| {
                Error::new(
                    "file_picker",
                    Category::DependencyUnavailable,
                    SOURCE,
                    "Диалог выбора файла недоступен.",
                )
            })?;
    if files.is_empty() {
        return Ok(None);
    }
    if files.len() != 1 {
        return Err(invalid("Выберите один файл."));
    }
    let path = PathBuf::from(&files[0]);
    require_local(&path)?;
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .ok_or_else(|| invalid("Ожидается локальный файл."))?;
    *state
        .0
        .lock()
        .map_err(|_| invalid("Выбор файла недоступен."))? = Some((path, Instant::now()));
    Ok(Some(name))
}

#[tauri::command]
pub(crate) fn toolbox_hash_clear(state: State<'_, Toolbox>) {
    if let Ok(mut slot) = state.0.lock() {
        *slot = None;
    }
}

#[derive(Serialize)]
pub(crate) struct HashResult {
    hex: String,
    size: u64,
    elapsed_ms: u64,
}
#[tauri::command]
pub(crate) async fn toolbox_hash_file(
    app: AppHandle,
    core: State<'_, CoreState>,
    state: State<'_, Toolbox>,
    algorithm: crate::storage_intelligence::digest::Algorithm,
) -> Result<HashResult, Error> {
    let (path, _) = state
        .0
        .lock()
        .map_err(|_| invalid("Выбор файла недоступен."))?
        .take()
        .filter(|(_, at)| at.elapsed().as_secs() < 300)
        .ok_or_else(|| invalid("Выберите файл заново."))?;
    aurora_core::run(
        app,
        core.0.clone(),
        Kind::ToolboxHash,
        true,
        move |ticket| {
            let start = Instant::now();
            require_local(&path)?;
            let (hex, size) =
                crate::storage_intelligence::digest::hash_file(&path, algorithm, ticket)?;
            let result = HashResult {
                hex,
                size,
                elapsed_ms: start.elapsed().as_millis() as u64,
            };
            Ok(Done::new(
                result,
                Outcome::counts("Хеш локального файла вычислен.", 1, 0, Some(size)),
            ))
        },
    )
    .await
    .map_err(|f| f.error)
}

#[tauri::command]
pub(crate) async fn toolbox_hash_text(
    text: String,
    algorithm: crate::storage_intelligence::digest::Algorithm,
) -> Result<HashResult, Error> {
    if text.len() > TEXT_LIMIT {
        return Err(invalid("Лимит текста — 2 МиБ."));
    }
    aurora_core::background(move || {
        let start = Instant::now();
        let hex = crate::storage_intelligence::digest::hash_bytes(text.as_bytes(), algorithm)?;
        Ok(HashResult {
            hex,
            size: text.len() as u64,
            elapsed_ms: start.elapsed().as_millis() as u64,
        })
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn local_export_preserves_bytes_and_avoids_name_collisions() {
        let directory = tempfile::tempdir().unwrap();
        let bytes = &[0u8, 255, 13, 10, 239, 187, 191];
        let a = save_local(directory.path(), Export::Binary, bytes).unwrap();
        let b = save_local(directory.path(), Export::Binary, b"fixture").unwrap();
        assert_ne!(a, b);
        assert_eq!(a.extension().and_then(|s| s.to_str()), Some("bin"));
        assert_eq!(std::fs::read(a).unwrap(), bytes);
        assert_eq!(std::fs::read(b).unwrap(), b"fixture");
        assert!(save_local(std::path::Path::new("relative"), Export::Text, b"fixture").is_err());
    }

    #[test]
    fn text_comparison_uses_shared_diff_and_preserves_exactness() {
        use crate::storage_intelligence::text_diff::{Options, compare_with};
        let options =
            serde_json::from_str::<Options>(r#"{"spaces":true,"case":true,"line_endings":true}"#)
                .unwrap();
        let normalized =
            compare_with(b"Hello\r\n A \r\n", b"hello\na\n", options, || Ok(())).unwrap();
        assert_eq!((normalized.added, normalized.removed), (0, 0));
        let left = (0..14_000)
            .map(|i| format!("Original line {i}\n"))
            .collect::<String>();
        let right = left.replace("line", "replacement");
        let start = Instant::now();
        let diff = compare_with(
            left.as_bytes(),
            right.as_bytes(),
            Options::default(),
            || Ok(()),
        )
        .unwrap();
        eprintln!(
            "toolbox_text_diff_ms={} input_bytes={} both_approximate={} limited={}",
            start.elapsed().as_millis(),
            left.len() + right.len(),
            diff.approximate,
            diff.truncated
        );
        assert!(diff.truncated);
        assert!(
            compare_with(b"x", b"y", Options::default(), || Err(Error::cancelled(
                SOURCE
            )))
            .is_err()
        );
    }

    #[test]
    #[ignore = "opt-in QR fixture for an independent decoder"]
    fn write_qr_fixture() {
        let directory = PathBuf::from(std::env::var_os("AURORA_TOOLBOX_QA").expect("QA directory"));
        let start = Instant::now();
        let contact = std::fs::read_to_string(directory.join("fixture-contact.txt")).ok();
        let fixtures = [
            (
                "fixture-unicode",
                "Aurora · Привет, мир! · 🙂",
                Correction::Q,
            ),
            (
                "fixture-wifi",
                r#"WIFI:T:WPA;S:Сеть\;A\:B;P:p\\ass\,\";H:true;;"#,
                Correction::M,
            ),
            (
                "fixture-url",
                "https://example.org/path?fixture=1",
                Correction::H,
            ),
        ];
        let count = fixtures.len() + usize::from(contact.is_some());
        for (name, text, correction) in fixtures.into_iter().chain(
            contact
                .as_deref()
                .map(|text| ("fixture-contact", text, Correction::M)),
        ) {
            let code = matrix(text, correction).unwrap();
            let width = (code.width + 8) * 8;
            let mut pgm = format!("P5\n{width} {width}\n255\n").into_bytes();
            for y in 0..width {
                for x in 0..width {
                    let row = (y / 8).checked_sub(4);
                    let col = (x / 8).checked_sub(4);
                    let dark = row
                        .zip(col)
                        .filter(|(y, x)| *y < code.width && *x < code.width)
                        .is_some_and(|(y, x)| code.dark[y * code.width + x]);
                    pgm.push(if dark { 0 } else { 255 });
                }
            }
            std::fs::write(directory.join(format!("{name}.pgm")), pgm).unwrap();
        }
        eprintln!(
            "toolbox_qr_{count}_fixtures_ms={}",
            start.elapsed().as_millis()
        );
    }

    #[test]
    fn qr_matrix_is_square_and_bounded() {
        let result = matrix("WIFI:T:WPA;S:Ж\u{00e9};P:test;;", Correction::M).unwrap();
        assert_eq!(result.width * result.width, result.dark.len());
        assert!(result.dark[0]);
        assert!(matrix(&"x".repeat(2954), Correction::L).is_err());
        assert!(matrix(&"x".repeat(2950), Correction::H).is_err());
    }
}
