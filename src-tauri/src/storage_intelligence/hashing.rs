use super::files::*;
use crate::{
    aurora_core::{
        contracts::{Error, Outcome},
        operations::{Done, Ticket},
    },
    storage_index::StorageIndex,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::HashSet,
    fs::File,
    io::{Seek, SeekFrom},
    path::Path,
};

const PART: usize = 64 * 1024;

pub(super) fn partial(
    file: &mut File,
    stamp: Stamp,
    bytes: &mut u64,
    ticket: &Ticket,
) -> Result<[u8; 32], Error> {
    let mut hash = Sha256::new();
    let mut buffer = vec![0; PART];
    hash.update(stamp.size.to_le_bytes());
    let positions = if stamp.size > PART as u64 {
        [
            Some(0),
            Some(stamp.size.saturating_sub(PART as u64).max(PART as u64)),
        ]
    } else {
        [Some(0), None]
    };
    for position in positions.into_iter().flatten() {
        cancelled(ticket)?;
        file.seek(SeekFrom::Start(position))
            .map_err(|e| file_error(&e))?;
        let len = stamp.size.saturating_sub(position).min(PART as u64) as usize;
        let mut total = 0;
        while total < len {
            let count = read(file, &mut buffer[total..len], bytes)?;
            if count == 0 {
                return Err(changed());
            }
            total += count;
        }
        hash.update(&buffer[..len]);
    }
    verify(file, stamp)?;
    Ok(hash.finalize().into())
}

pub(super) fn stream(
    file: &mut File,
    stamp: Stamp,
    bytes: &mut u64,
    ticket: &Ticket,
    on_read: impl FnMut(u64),
) -> Result<[u8; 32], Error> {
    stream_with_deadline(file, stamp, bytes, ticket, None, on_read)
}

pub(super) fn stream_with_deadline(
    file: &mut File,
    stamp: Stamp,
    bytes: &mut u64,
    ticket: &Ticket,
    deadline: Option<std::time::Instant>,
    mut on_read: impl FnMut(u64),
) -> Result<[u8; 32], Error> {
    let mut hash = Sha256::new();
    let mut buffer = vec![0; CHUNK];
    let mut read_total = 0u64;
    loop {
        cancelled(ticket)?;
        if deadline.is_some_and(|limit| std::time::Instant::now() >= limit) {
            return Err(Error::new(
                "file_hash_timeout",
                crate::aurora_core::contracts::Category::Timeout,
                SOURCE,
                "Истекло время вычисления SHA-256.",
            ));
        }
        let count = read(file, &mut buffer, bytes)?;
        if count == 0 {
            break;
        }
        read_total = read_total.saturating_add(count as u64);
        if read_total > stamp.size {
            return Err(changed());
        }
        hash.update(&buffer[..count]);
        on_read(read_total);
    }
    if read_total != stamp.size {
        return Err(changed());
    }
    verify(file, stamp)?;
    Ok(hash.finalize().into())
}

pub(super) fn equal(
    left: (&mut File, Stamp),
    right: (&mut File, Stamp),
    bytes: &mut u64,
    ticket: &Ticket,
) -> Result<bool, Error> {
    if left.1.size != right.1.size {
        return Ok(false);
    }
    let mut a = vec![0; CHUNK];
    let mut b = vec![0; CHUNK];
    let mut remainder = left.1.size;
    while remainder > 0 {
        cancelled(ticket)?;
        let size = remainder.min(CHUNK as u64) as usize;
        for (file, buffer) in [(&mut *left.0, &mut a), (&mut *right.0, &mut b)] {
            let mut n = 0;
            while n < size {
                let got = read(file, &mut buffer[n..size], bytes)?;
                if got == 0 {
                    return Err(changed());
                }
                n += got;
            }
        }
        if a[..size] != b[..size] {
            return Ok(false);
        }
        remainder -= size as u64;
    }
    verify(left.0, left.1)?;
    verify(right.0, right.1)?;
    Ok(true)
}

pub(super) fn hex(digest: &[u8; 32]) -> String {
    use std::fmt::Write;
    let mut result = String::with_capacity(64);
    for byte in digest {
        let _ = write!(result, "{byte:02x}");
    }
    result
}

fn expected(input: &str) -> Result<String, Error> {
    let value = input.trim();
    if value.len() != 64 || !value.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(Error::invalid(
            SOURCE,
            "Ожидаемый SHA‑256 должен состоять из 64 шестнадцатеричных символов.",
        ));
    }
    Ok(value.to_ascii_lowercase())
}

#[derive(Deserialize)]
pub(crate) struct HashInput {
    pub id: String,
    pub expected: Option<String>,
}

#[derive(Clone, Serialize)]
pub(crate) struct HashRow {
    pub(super) id: String,
    pub(super) file: Option<FileRow>,
    pub(super) path: String,
    pub(super) sha256: Option<String>,
    pub(super) expected_match: Option<bool>,
    pub(super) error: Option<Error>,
}

#[derive(Clone, Serialize)]
pub(crate) struct HashBatch {
    pub(super) result_id: String,
    pub(super) rows: Vec<HashRow>,
    pub(super) bytes_read: u64,
    pub(super) elapsed_ms: u64,
}

impl HashBatch {
    pub(super) fn write_report(
        &self,
        ticket: &Ticket,
        output: &mut impl std::io::Write,
    ) -> Result<(), Error> {
        use crate::aurora_core::reports::write_csv_record;
        write_csv_record(output, &["Путь", "SHA-256", "Проверка", "Ошибка"])?;
        for item in &self.rows {
            cancelled(ticket)?;
            let status = match item.expected_match {
                Some(true) => "Совпадает",
                Some(false) => "Не совпадает",
                None => "",
            };
            write_csv_record(
                output,
                &[
                    &item.path,
                    item.sha256.as_deref().unwrap_or_default(),
                    status,
                    item.error
                        .as_ref()
                        .map_or("", |error| error.message.as_str()),
                ],
            )?;
        }
        Ok(())
    }
}

fn hash_file(
    path: &Path,
    id: &str,
    size: crate::storage_index::IndexedStamp,
    wanted: Option<&str>,
    bytes: &mut u64,
    ticket: &Ticket,
    on_read: impl FnMut(u64),
) -> Result<HashRow, Error> {
    let (mut handle, stamp) = open(path, size, None)?;
    let sha256 = hex(&stream(&mut handle, stamp, bytes, ticket, on_read)?);
    Ok(HashRow {
        id: id.into(),
        file: Some(row(path, id, stamp)),
        path: path.to_string_lossy().into_owned(),
        expected_match: wanted.map(|expected| expected == sha256),
        sha256: Some(sha256),
        error: None,
    })
}

pub(super) fn batch(
    index: &StorageIndex,
    input: Vec<HashInput>,
    ticket: &Ticket,
) -> Result<Done<HashBatch>, Error> {
    let start = std::time::Instant::now();
    if input.is_empty() || input.len() > 32 {
        return Err(Error::invalid(SOURCE, "Выберите от 1 до 32 файлов."));
    }
    let mut ids = HashSet::new();
    let jobs = input
        .into_iter()
        .map(|item| {
            if !ids.insert(item.id.clone()) {
                return Err(Error::invalid(SOURCE, "Файл выбран дважды."));
            }
            let expected = item.expected.as_deref().map(expected).transpose()?;
            let (path, size) = resolve(index, &item.id)?;
            Ok((item.id, path, size, expected))
        })
        .collect::<Result<Vec<_>, Error>>()?;
    let total = jobs.len();
    let mut rows = Vec::with_capacity(total);
    let (mut bytes_read, mut unreadable, mut mismatched) = (0, 0, 0);
    let total_work = jobs
        .iter()
        .map(|(_, _, size, _)| u128::from(size.bytes.max(1)))
        .sum::<u128>();
    let mut visited = 0u128;
    let mut last_percent = 0;
    const STAGE: &str = "Чтение файлов для SHA‑256";
    ticket.progress(STAGE, Some(0));
    for (id, path, size, wanted) in jobs {
        cancelled(ticket)?;
        let mut progress = |bytes: u64| {
            let percent = (((visited + u128::from(bytes)) * 100 / total_work) as u8).min(99);
            if percent != last_percent {
                last_percent = percent;
                ticket.progress(STAGE, Some(percent));
            }
        };
        let result = hash_file(
            &path,
            &id,
            size,
            wanted.as_deref(),
            &mut bytes_read,
            ticket,
            &mut progress,
        );
        progress(size.bytes.max(1));
        visited += u128::from(size.bytes.max(1));
        match result {
            Ok(result) => {
                mismatched += u64::from(result.expected_match == Some(false));
                rows.push(result);
            }
            Err(err) => {
                cancelled(ticket)?;
                unreadable += 1;
                rows.push(HashRow {
                    id,
                    path: path.to_string_lossy().into_owned(),
                    file: None,
                    sha256: None,
                    expected_match: None,
                    error: Some(err),
                });
            }
        }
    }
    ticket.freeze("Публикация хешей")?;
    let snapshot = HashBatch {
        result_id: ticket.id().into(),
        rows,
        bytes_read,
        elapsed_ms: start.elapsed().as_millis() as u64,
    };
    let summary = Outcome::counts(
        if unreadable == total as u64 {
            "Ни один выбранный файл не удалось прочитать."
        } else {
            "Проверка SHA‑256 завершена."
        },
        total as u64 - unreadable,
        unreadable,
        Some(bytes_read),
    );
    let mut result = Done::new(snapshot, summary);
    result.warnings.push(super::files::INDEX_SCOPE.into());
    if mismatched > 0 {
        result
            .warnings
            .push("Некоторые хеши не совпали с ожидаемыми.".into());
    }
    if unreadable > 0 {
        result
            .warnings
            .push("Некоторые файлы не удалось прочитать.".into());
    }
    Ok(result)
}

#[test]
fn parses_expected_sha256_without_loose_matching() {
    assert_eq!(
        expected(&format!(" {} ", "AB".repeat(32))).unwrap(),
        "ab".repeat(32)
    );
    assert!(expected(&"a".repeat(63)).is_err());
    assert!(expected(&"z".repeat(64)).is_err());
}
