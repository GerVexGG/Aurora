use super::{
    files::{self, CHUNK, Stamp},
    hashing, text_diff,
};
use crate::aurora_core::{
    contracts::{Error, Outcome},
    operations::{Done, Ticket},
    reports::write_csv_record as csv,
};
use serde::{Deserialize, Serialize};
use std::{
    fs::File,
    io::{Seek, SeekFrom, Write},
    path::Path,
    time::Instant,
};

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Mode {
    Quick,
    Binary,
    Text,
}

#[derive(Clone, Serialize)]
pub(crate) struct Summary {
    pub result_id: String,
    pub(super) indexed_source: bool,
    pub status: &'static str,
    pub elapsed_ms: u128,
    pub left: Basic,
    pub right: Basic,
    pub bytes_read: u64,
    pub matched_prefix: Option<u64>,
    pub hex: Option<Hex>,
    pub text: Option<text_diff::TextResult>,
}
#[derive(Clone, Serialize)]
pub(crate) struct Basic {
    size: u64,
    modified: Option<u64>,
    content_type: String,
    sha256: Option<String>,
}
#[derive(Clone, Serialize)]
pub(crate) struct Hex {
    first_difference: u64,
    offset: u64,
    left: Vec<u8>,
    right: Vec<u8>,
}
fn read_at(
    file: &mut File,
    start: u64,
    output: &mut [u8],
    bytes: &mut u64,
    ticket: &Ticket,
) -> Result<usize, Error> {
    file.seek(SeekFrom::Start(start))
        .map_err(|e| files::file_error(&e))?;
    let mut cursor = 0;
    while cursor < output.len() {
        files::cancelled(ticket)?;
        let len = output.len().min(cursor + CHUNK);
        let count = files::read(file, &mut output[cursor..len], bytes)?;
        if count == 0 {
            break;
        }
        cursor += count;
    }
    Ok(cursor)
}
fn some_bytes(
    file: &mut File,
    start: u64,
    length: usize,
    bytes: &mut u64,
    ticket: &Ticket,
) -> Result<Vec<u8>, Error> {
    let mut buf = vec![0; length];
    let n = read_at(file, start, &mut buf, bytes, ticket)?;
    buf.truncate(n);
    Ok(buf)
}
fn basic(
    file: &mut File,
    stamp: Stamp,
    path: &Path,
    sha: bool,
    bytes: &mut u64,
    ticket: &Ticket,
) -> Result<Basic, Error> {
    let sample = some_bytes(file, 0, 512, bytes, ticket)?;
    let content_type = super::file_details::content_type(&sample, path);
    let sha256 = if sha {
        file.rewind().map_err(|e| files::file_error(&e))?;
        Some(hashing::hex(&hashing::stream(
            file,
            stamp,
            bytes,
            ticket,
            |_| {},
        )?))
    } else {
        None
    };
    Ok(Basic {
        size: stamp.size,
        modified: stamp.modified,
        content_type,
        sha256,
    })
}

pub(super) fn compare(
    a: (File, Stamp, &Path),
    b: (File, Stamp, &Path),
    mode: Mode,
    sha: bool,
    options: text_diff::Options,
    ticket: &Ticket,
) -> Result<Done<Summary>, Error> {
    let (mut left, sa, pa) = a;
    let (mut right, sb, pb) = b;
    let start = Instant::now();
    let mut bytes = 0;
    ticket.progress(
        if sha {
            "Чтение свойств и SHA-256"
        } else {
            "Чтение свойств"
        },
        None,
    );
    let left_info = basic(&mut left, sa, pa, sha, &mut bytes, ticket)?;
    let right_info = basic(&mut right, sb, pb, sha, &mut bytes, ticket)?;
    let mut result = Summary {
        result_id: ticket.id().into(),
        indexed_source: false,
        status: "partial",
        elapsed_ms: 0,
        left: left_info,
        right: right_info,
        bytes_read: 0,
        matched_prefix: None,
        hex: None,
        text: None,
    };
    match mode {
        Mode::Quick => {
            if sa.size != sb.size || (sha && result.left.sha256 != result.right.sha256) {
                result.status = "different";
            }
        }
        Mode::Binary => {
            let length = sa.size.min(sb.size);
            let mut offset = 0;
            let mut a = vec![0; CHUNK];
            let mut b = vec![0; CHUNK];
            let mut mismatch = None;
            let mut progress = None;
            while offset < length {
                files::cancelled(ticket)?;
                let amount = (length - offset).min(CHUNK as u64) as usize;
                if read_at(&mut left, offset, &mut a[..amount], &mut bytes, ticket)? != amount
                    || read_at(&mut right, offset, &mut b[..amount], &mut bytes, ticket)? != amount
                {
                    return Err(files::changed());
                }
                if a[..amount] != b[..amount] {
                    if let Some(index) = a[..amount]
                        .iter()
                        .zip(&b[..amount])
                        .position(|(l, r)| l != r)
                    {
                        mismatch = Some(offset + index as u64);
                    }
                    break;
                }
                offset += amount as u64;
                let updated = Some((u128::from(offset) * 99 / u128::from(length)) as u8);
                if updated != progress {
                    progress = updated;
                    ticket.progress("Побайтовое сравнение", progress);
                }
            }
            let mismatch = mismatch.or_else(|| (sa.size != sb.size).then_some(length));
            result.matched_prefix = Some(mismatch.unwrap_or(length));
            if let Some(first_difference) = mismatch {
                let offset = first_difference.saturating_sub(32);
                result.hex = Some(Hex {
                    first_difference,
                    offset,
                    left: some_bytes(&mut left, offset, 96, &mut bytes, ticket)?,
                    right: some_bytes(&mut right, offset, 96, &mut bytes, ticket)?,
                });
                result.status = "different";
            } else {
                result.status = "identical";
            }
        }
        Mode::Text => {
            if sa.size.max(sb.size) > text_diff::MAX_BYTES {
                return Err(text_diff::limit());
            }
            ticket.progress("Чтение текста", Some(10));
            let a = some_bytes(&mut left, 0, sa.size as usize, &mut bytes, ticket)?;
            let b = some_bytes(&mut right, 0, sb.size as usize, &mut bytes, ticket)?;
            ticket.progress("Сравнение строк", None);
            let text = text_diff::compare(&a, &b, options, ticket)?;
            result.status = if a == b {
                "identical"
            } else if text.equivalent {
                "equivalent"
            } else if text.truncated || text.approximate {
                "partial"
            } else {
                "different"
            };
            result.text = Some(text);
        }
    }
    files::verify(&left, sa)?;
    files::verify(&right, sb)?;
    result.bytes_read = bytes;
    result.elapsed_ms = start.elapsed().as_millis();
    ticket.freeze("Публикация результата")?;
    let outcome = Outcome::counts(
        match result.status {
            "identical" => "Файлы побайтово совпали.",
            "equivalent" => "Тексты совпали по выбранным правилам.",
            "different" => "Обнаружены различия.",
            _ => "Сравнение завершено с ограничениями выбранного режима.",
        },
        2,
        0,
        Some(bytes),
    );
    let warnings = if result.status == "partial" {
        vec!["Режим не подтверждает полную идентичность.".into()]
    } else {
        Vec::new()
    };
    Ok(Done {
        value: result,
        result: outcome,
        warnings,
    })
}

impl Summary {
    pub(super) fn export(&self, output: &mut impl Write) -> Result<(), Error> {
        csv(output, &["Статус", self.status])?;
        if self.indexed_source {
            files::write_index_scope(output)?;
        }
        csv(output, &["Размер A", &self.left.size.to_string()])?;
        csv(output, &["Размер B", &self.right.size.to_string()])?;
        if let Some(prefix) = self.matched_prefix {
            csv(output, &["Совпавший префикс", &prefix.to_string()])?;
        }
        if let Some(hex) = &self.hex {
            csv(
                output,
                &["Первое различие", &hex.first_difference.to_string()],
            )?;
        }
        if let Some(text) = &self.text {
            text.export(output)?;
        }
        Ok(())
    }
}
