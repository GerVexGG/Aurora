use super::{contracts::*, history::atomic_file};
use serde::Serialize;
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

pub(crate) fn local_directory(path: &Path) -> Result<PathBuf, Error> {
    if !path.is_absolute() {
        return Err(Error::invalid(
            "reports",
            "Выберите абсолютный путь к папке.",
        ));
    }
    let resolved = path.canonicalize().map_err(|e| Error::io("reports", &e))?;
    #[cfg(windows)]
    if !matches!(resolved.components().next(), Some(std::path::Component::Prefix(prefix)) if matches!(prefix.kind(), std::path::Prefix::VerbatimDisk(_) | std::path::Prefix::Disk(_)))
    {
        return Err(Error::invalid(
            "reports",
            "Выберите папку на локальном диске.",
        ));
    }
    if !resolved.is_dir() {
        return Err(Error::invalid(
            "reports",
            "Выбранный путь не является папкой.",
        ));
    }
    Ok(resolved)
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
    let dest = directory.join(format!("aurora-{subject}-{}.csv", ticket.id()));
    let mut temp =
        tempfile::NamedTempFile::new_in(directory).map_err(|e| Error::io("reports", &e))?;
    {
        let mut buffer = std::io::BufWriter::new(temp.as_file_mut());
        buffer
            .write_all(b"\xef\xbb\xbf")
            .map_err(|e| Error::io("reports", &e))?;
        write(&mut buffer)?;
        buffer.flush().map_err(|e| Error::io("reports", &e))?;
    }
    temp.as_file()
        .sync_all()
        .map_err(|e| Error::io("reports", &e))?;
    ticket.freeze("Сохранение отчёта")?;
    temp.persist_noclobber(&dest)
        .map_err(|e| Error::io("reports", &e.error))?;
    Ok(dest)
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
    let path = dir.join(format!("aurora-{}-{}.{}", id, operations.len(), ext));
    atomic_file(&path, &render(operations, format)?, replace)
        .map_err(|error| Error::io("reports", &error))?;
    Ok(path)
}

#[test]
fn escapes_html_and_csv() {
    assert_eq!(html("<script>&\""), "&lt;script&gt;&amp;&quot;");
    assert_eq!(csv(" =SUM(1,2)"), "\"' =SUM(1,2)\"");
    assert_eq!(csv("Имя, \"тест\""), "\"Имя, \"\"тест\"\"\"");
    assert!(csv("\nhello").starts_with("\"'"));
}
