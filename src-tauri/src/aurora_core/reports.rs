use super::contracts::*;
use crate::verified_output::Directory;
use serde::Serialize;
use std::io::Write;
use std::path::{Path, PathBuf};

const LIMITS: &str = "В отчёт входят сводки. Пути, содержимое файлов, команды и секреты исключены.";

#[derive(Serialize)]
struct Report<'a> {
    aurora_version: &'static str,
    limitations: &'static str,
    operations: &'a [Operation],
}

fn html(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}
fn csv(text: &str) -> String {
    let first = text
        .trim_start_matches(|c: char| c.is_whitespace() || c.is_control())
        .chars()
        .next();
    let protect = text.starts_with(['\r', '\n', '\t']) || first.is_some_and(|c| "=+-@".contains(c));
    format!(
        "\"{}{}\"",
        if protect { "'" } else { "" },
        text.replace('"', "\"\"")
    )
}
fn cells(op: &Operation) -> Vec<String> {
    vec![
        env!("CARGO_PKG_VERSION").into(),
        op.id.clone(),
        op.module.clone(),
        op.title.clone(),
        op.status.label().into(),
        op.created_at.to_string(),
        op.finished_at
            .zip(op.started_at)
            .map(|(end, start)| end.saturating_sub(start).to_string())
            .unwrap_or_default(),
        op.result
            .as_ref()
            .map(|r| r.summary.clone())
            .unwrap_or_default(),
        op.result
            .as_ref()
            .map(|r| r.processed.to_string())
            .unwrap_or_default(),
        op.result
            .as_ref()
            .map(|r| r.errors.to_string())
            .unwrap_or_default(),
        op.warnings.join("; "),
        op.error
            .as_ref()
            .map(|e| format!("{} ({})", e.message, e.code))
            .unwrap_or_default(),
        LIMITS.into(),
    ]
}
const COLUMNS: [&str; 13] = [
    "AURORA",
    "ID",
    "Модуль",
    "Операция",
    "Статус",
    "Unix, мс",
    "Длительность, мс",
    "Результат",
    "Обработано",
    "Ошибок",
    "Предупреждения",
    "Ошибка",
    "Ограничения",
];

fn render(operations: &[Operation], format: ReportFormat) -> Result<Vec<u8>, Error> {
    let rows = operations.iter().map(cells);
    let content = match format {
        ReportFormat::Json => {
            return serde_json::to_vec_pretty(&Report {
                aurora_version: env!("CARGO_PKG_VERSION"),
                limitations: LIMITS,
                operations,
            })
            .map_err(|_| {
                Error::new(
                    "report_serialization",
                    Category::InternalError,
                    "reports",
                    "Не удалось сформировать отчёт.",
                )
            });
        }
        ReportFormat::Csv => {
            let header = COLUMNS
                .iter()
                .map(|cell| csv(cell))
                .collect::<Vec<_>>()
                .join(",");
            let mut output = format!("\u{feff}{header}\r\n");
            for row in rows {
                output.push_str(
                    &row.iter()
                        .map(|cell| csv(cell))
                        .collect::<Vec<_>>()
                        .join(","),
                );
                output.push_str("\r\n");
            }
            output
        }
        ReportFormat::Html => {
            let mut output = String::from(
                "<!doctype html><html lang=\"ru\"><meta charset=\"utf-8\"><meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'\"><title>Отчёт AURORA</title><h1>Отчёт AURORA</h1><table border=\"1\"><thead><tr>",
            );
            for column in COLUMNS {
                output.push_str(&format!("<th>{}</th>", html(column)));
            }
            output.push_str("</tr></thead><tbody>");
            for row in rows {
                output.push_str("<tr>");
                for cell in row {
                    output.push_str(&format!("<td>{}</td>", html(&cell)));
                }
                output.push_str("</tr>");
            }
            output.push_str("</tbody></table></html>");
            output
        }
    };
    Ok(content.into_bytes())
}

pub(crate) fn local_directory(path: &Path) -> Result<Directory, Error> {
    Directory::open(path).map_err(|error| Error::io("reports", &error))
}

fn publish_report(directory: &Directory, name: &str, bytes: &[u8]) -> Result<PathBuf, Error> {
    let mut stage = directory.stage().map_err(|e| Error::io("reports", &e))?;
    stage
        .file_mut()
        .write_all(bytes)
        .and_then(|()| stage.file_mut().sync_all())
        .map_err(|e| Error::io("reports", &e))?;
    stage
        .publish(std::ffi::OsStr::new(name))
        .map_err(|e| Error::io("reports", &e))
}

pub(crate) fn write_csv_record(
    output: &mut impl std::io::Write,
    fields: &[&str],
) -> Result<(), Error> {
    let line = fields
        .iter()
        .map(|field| csv(field))
        .collect::<Vec<_>>()
        .join(",");
    writeln!(output, "{line}\r").map_err(|error| Error::io("reports", &error))
}

pub(crate) fn export_csv(
    directory: &Path,
    subject: &'static str,
    ticket: &super::operations::Ticket,
    write: impl FnOnce(&mut std::io::BufWriter<&mut std::fs::File>) -> Result<(), Error>,
) -> Result<PathBuf, Error> {
    use std::io::Write;
    let directory = local_directory(directory)?;
    let name = format!("aurora-{subject}-{}.csv", ticket.id());
    let mut temp = directory.stage().map_err(|e| Error::io("reports", &e))?;
    {
        let mut buffer = std::io::BufWriter::new(temp.file_mut());
        buffer
            .write_all(b"\xef\xbb\xbf")
            .map_err(|e| Error::io("reports", &e))?;
        write(&mut buffer)?;
        buffer.flush().map_err(|e| Error::io("reports", &e))?;
    }
    temp.file_mut()
        .sync_all()
        .map_err(|e| Error::io("reports", &e))?;
    ticket.freeze("Сохранение отчёта")?;
    temp.publish(std::ffi::OsStr::new(&name))
        .map_err(|e| Error::io("reports", &e))
}

pub(crate) fn export(
    directory: &Path,
    operations: &[Operation],
    format: ReportFormat,
    replace: bool,
) -> Result<PathBuf, Error> {
    if operations.is_empty()
        || operations.len() > 50
        || operations.iter().any(|op| !op.status.terminal())
    {
        return Err(Error::invalid(
            "reports",
            "Выберите от 1 до 50 завершённых операций.",
        ));
    }
    let dir = local_directory(directory)?;
    let id = &operations[0].id;
    if !id.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-') || id.len() > 64 || id.is_empty() {
        return Err(Error::invalid(
            "reports",
            "Идентификатор операции повреждён.",
        ));
    }
    let ext = match format {
        ReportFormat::Json => "json",
        ReportFormat::Csv => "csv",
        ReportFormat::Html => "html",
    };
    if replace {
        return Err(Error::new(
            "replace_unavailable",
            Category::Conflict,
            "reports",
            "Безопасная замена существующего отчёта недоступна. Выберите другой каталог.",
        ));
    }
    publish_report(
        &dir,
        &format!("aurora-{}-{}.{}", id, operations.len(), ext),
        &render(operations, format)?,
    )
}

const AUTO_PREFIX: &str = "aurora-auto-";
static AUTO_EXPORT_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

pub(crate) fn export_automatic(config: &AutoExport, op: &Operation) -> Result<PathBuf, Error> {
    config.validate()?;
    if !op.status.terminal() || !config.accepts(op.kind) {
        return Err(Error::invalid(
            "reports",
            "Операция не входит в настройки автоэкспорта.",
        ));
    }
    if !op.id.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-')
        || op.id.len() > 64
        || op.id.is_empty()
    {
        return Err(Error::invalid(
            "reports",
            "Идентификатор операции повреждён.",
        ));
    }
    let (module, title) = op.kind.names();
    let safe = Operation {
        id: op.id.clone(),
        module: module.into(),
        kind: op.kind,
        title: title.into(),
        status: op.status,
        created_at: op.created_at,
        started_at: op.started_at,
        finished_at: op.finished_at,
        progress: None,
        stage: op.status.label().into(),
        can_cancel: false,
        result: op.result.as_ref().map(|result| {
            Outcome::counts(op.status.label(), result.processed, result.errors, None)
        }),
        error: None,
        warnings: Vec::new(),
        rollback: RollbackState::Unavailable,
    };
    let bytes = render(&[safe], config.format)?;
    let maximum = u64::from(config.max_total_mib) * 1024 * 1024;
    let quota = || {
        Error::new(
            "auto_export_quota",
            Category::ResourceBusy,
            "reports",
            "Достигнут лимит автоэкспорта. Выберите другую папку или освободите место.",
        )
    };
    let _locked = AUTO_EXPORT_LOCK.lock().map_err(|_| {
        Error::new(
            "auto_export_lock",
            Category::InternalError,
            "reports",
            "Автоматический экспорт временно недоступен.",
        )
    })?;
    let dir = local_directory(&config.directory)?;
    if config.directory_identity.as_deref()
        != Some(
            dir.identity()
                .map_err(|e| Error::io("reports", &e))?
                .as_str(),
        )
    {
        return Err(Error::new(
            "report_directory_changed",
            Category::Conflict,
            "reports",
            "Папка автоэкспорта изменилась или ещё не подтверждена. Выберите её снова в настройках.",
        ));
    }
    let mut occupied = bytes.len() as u64;
    let mut count = 1;
    for (index, entry) in std::fs::read_dir(dir.path())
        .map_err(|e| Error::io("reports", &e))?
        .enumerate()
    {
        if index >= 25_000 {
            return Err(Error::new(
                "auto_export_directory_limit",
                Category::ResourceBusy,
                "reports",
                "Слишком много записей для проверки лимита. Выберите отдельную папку.",
            ));
        }
        let entry = entry.map_err(|e| Error::io("reports", &e))?;
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.starts_with(AUTO_PREFIX)
            && name
                .rsplit_once('.')
                .is_some_and(|(_, ext)| matches!(ext, "json" | "csv" | "html"))
            && entry
                .file_type()
                .map_err(|e| Error::io("reports", &e))?
                .is_file()
        {
            count += 1;
            occupied = occupied.saturating_add(
                entry
                    .metadata()
                    .map_err(|e| Error::io("reports", &e))?
                    .len(),
            );
            if count > config.max_files || occupied > maximum {
                return Err(quota());
            }
        }
    }
    if occupied > maximum {
        return Err(quota());
    }
    let ext = match config.format {
        ReportFormat::Json => "json",
        ReportFormat::Csv => "csv",
        ReportFormat::Html => "html",
    };
    publish_report(&dir, &format!("{AUTO_PREFIX}{}.{ext}", op.id), &bytes)
}

pub(crate) fn export_stream(
    directory: &Path,
    subject: &'static str,
    title: &'static str,
    ticket: &super::operations::Ticket,
    format: ReportFormat,
    columns: &[&str],
    write: impl FnOnce(
        &mut dyn std::io::Write,
        &dyn Fn(&mut dyn std::io::Write, &[String]) -> Result<(), Error>,
    ) -> Result<(), Error>,
) -> Result<PathBuf, Error> {
    use std::io::Write;
    let directory = local_directory(directory)?;
    let ext = match format {
        ReportFormat::Csv => "csv",
        ReportFormat::Json => "json",
        ReportFormat::Html => "html",
    };
    let name = format!("aurora-{subject}-{}.{ext}", ticket.id());
    let mut temp = directory.stage().map_err(|e| Error::io("reports", &e))?;
    {
        let mut out = std::io::BufWriter::new(temp.file_mut());
        let put = |output: &mut dyn Write, bytes: &[u8]| {
            output
                .write_all(bytes)
                .map_err(|e| Error::io("reports", &e))
        };
        match format {
            ReportFormat::Csv => {
                put(&mut out, b"\xef\xbb\xbf")?;
                write_csv_record(&mut out, columns)?;
            }
            ReportFormat::Html => {
                put(&mut out, format!("<!doctype html><html lang=\"ru\"><meta charset=\"utf-8\"><meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'\"><title>{title}</title><h1>{title}</h1><table border=\"1\"><thead><tr>").as_bytes())?;
                for column in columns {
                    put(&mut out, format!("<th>{}</th>", html(column)).as_bytes())?;
                }
                put(&mut out, b"</tr></thead><tbody>")?;
            }
            ReportFormat::Json => put(&mut out, b"{\"schema\":1,\"frames\":[")?,
        }
        let renderer = |output: &mut dyn Write, row: &[String]| match format {
            ReportFormat::Csv => {
                let fields = row.iter().map(|v| csv(v)).collect::<Vec<_>>().join(",");
                put(output, format!("{fields}\r\n").as_bytes())
            }
            ReportFormat::Html => {
                let cells = row
                    .iter()
                    .map(|v| format!("<td>{}</td>", html(v)))
                    .collect::<String>();
                put(output, format!("<tr>{cells}</tr>").as_bytes())
            }
            ReportFormat::Json => Ok(()),
        };
        write(&mut out, &renderer)?;
        match format {
            ReportFormat::Csv => {}
            ReportFormat::Html => put(&mut out, b"</tbody></table></html>")?,
            ReportFormat::Json => put(&mut out, b"]}\n")?,
        }
        out.flush().map_err(|e| Error::io("reports", &e))?;
    }
    temp.file_mut()
        .sync_all()
        .map_err(|e| Error::io("reports", &e))?;
    ticket.freeze("Сохранение отчёта")?;
    temp.publish(std::ffi::OsStr::new(&name))
        .map_err(|e| Error::io("reports", &e))
}

#[test]
fn escapes_html_and_csv() {
    assert_eq!(html("<script>&\""), "&lt;script&gt;&amp;&quot;");
    assert_eq!(csv(" =SUM(1,2)"), "\"' =SUM(1,2)\"");
    assert_eq!(csv("Имя, \"тест\""), "\"Имя, \"\"тест\"\"\"");
    assert!(csv("\nhello").starts_with("\"'"));
}

pub(crate) fn export_details(
    directory: &Path,
    subject: &'static str,
    ticket: &super::operations::Ticket,
    format: ReportFormat,
    payload: &impl Serialize,
    columns: &[&str],
    rows: &[Vec<String>],
) -> Result<PathBuf, Error> {
    if matches!(format, ReportFormat::Csv) {
        return export_csv(directory, subject, ticket, |out| {
            write_csv_record(out, columns)?;
            for row in rows {
                if ticket.cancelled() {
                    return Err(Error::cancelled("reports"));
                }
                let refs: Vec<_> = row.iter().map(String::as_str).collect();
                write_csv_record(out, &refs)?;
            }
            Ok(())
        });
    }
    let directory = local_directory(directory)?;
    let ext = if matches!(format, ReportFormat::Json) {
        "json"
    } else {
        "html"
    };
    let name = format!("aurora-{subject}-{}.{ext}", ticket.id());
    let data = match format {
        ReportFormat::Json => serde_json::to_vec_pretty(payload).map_err(|_| {
            Error::new(
                "report_serialization",
                Category::InternalError,
                "reports",
                "Не удалось сформировать отчёт.",
            )
        })?,
        ReportFormat::Html => {
            let title = match subject {
                "apps" => "Инвентаризация приложений AURORA",
                "services" => "Инвентаризация служб AURORA",
                "service-events" => "События служб AURORA",
                "hardware" => "Аппаратный отчёт AURORA",
                "system-diagnostics" => "Комплексная диагностика AURORA",
                _ => "Сетевой отчёт AURORA",
            };
            let mut text = format!(
                "<!doctype html><html lang=\"ru\"><meta charset=\"utf-8\"><meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'\"><title>{title}</title><h1>{title}</h1><table border=\"1\"><thead><tr>",
            );
            for col in columns {
                text.push_str(&format!("<th>{}</th>", html(col)));
            }
            text.push_str("</tr></thead><tbody>");
            for row in rows {
                if ticket.cancelled() {
                    return Err(Error::cancelled("reports"));
                }
                text.push_str("<tr>");
                for cell in row {
                    text.push_str(&format!("<td>{}</td>", html(cell)));
                }
                text.push_str("</tr>");
            }
            text.push_str("</tbody></table></html>");
            text.into_bytes()
        }
        ReportFormat::Csv => unreachable!("CSV delegates to the streaming exporter"),
    };
    ticket.freeze("Сохранение отчёта")?;
    publish_report(&directory, &name, &data)
}
