use super::files::{self, SOURCE, Stamp};
use crate::aurora_core::{
    contracts::{Category, Error, Outcome},
    operations::{Done, Ticket},
    reports::write_csv_record as csv,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet},
    fs::File,
    io::{Read, Seek, SeekFrom, Write},
    path::Path,
    time::Instant,
};

const MAX_RECORDS: u64 = 120_000;
const MAX_DIRECTORY: u64 = 24 * 1024 * 1024;

#[derive(Clone, Serialize)]
pub(crate) struct Summary {
    pub result_id: String,
    pub(super) indexed_source: bool,
    pub name: String,
    pub archive_size: u64,
    pub files: usize,
    pub directories: usize,
    pub declared_entries: u64,
    pub declared_bytes: String,
    pub compressed_bytes: String,
    pub ratio: Option<f64>,
    pub encrypted: usize,
    pub zip64: bool,
    pub duplicate_names: bool,
    pub warnings: usize,
    pub elapsed_ms: u128,
}

#[derive(Clone, Serialize)]
pub(crate) struct Entry {
    id: u64,
    name: String,
    path: String,
    size: String,
    compressed: String,
    ratio: Option<f64>,
    crc32: String,
    modified: Option<String>,
    method: String,
    encrypted: bool,
    directory: bool,
    warnings: Vec<&'static str>,
    #[serde(skip)]
    size_order: u64,
}
pub(super) struct Archive {
    pub summary: Summary,
    entries: Vec<Entry>,
}

fn malformed() -> Error {
    Error::new(
        "zip_invalid",
        Category::InvalidInput,
        SOURCE,
        "Заголовки ZIP повреждены или имеют неподдерживаемую структуру.",
    )
}
fn limit() -> Error {
    Error::new(
        "zip_limit",
        Category::Unsupported,
        SOURCE,
        "Центральный каталог ZIP превышает 24 МиБ или 120 000 записей.",
    )
}
fn u16_at(bytes: &[u8], at: usize) -> u16 {
    u16::from_le_bytes(bytes[at..at + 2].try_into().unwrap())
}
fn u32_at(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap())
}
fn u64_at(bytes: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(bytes[at..at + 8].try_into().unwrap())
}
fn exact(file: &mut File, pos: u64, bytes: &mut [u8]) -> Result<(), Error> {
    file.seek(SeekFrom::Start(pos))
        .and_then(|_| file.read_exact(bytes))
        .map_err(|error| {
            if error.kind() == std::io::ErrorKind::UnexpectedEof {
                malformed()
            } else {
                files::file_error(&error)
            }
        })
}

// Preflight the end record before allowing the metadata library to allocate its tables.
fn directory(file: &mut File, size: u64) -> Result<(bool, u64, u64, u64), Error> {
    if size < 22 {
        return Err(malformed());
    }
    let count = size.min(65_557);
    let mut tail = vec![0; count as usize];
    exact(file, size - count, &mut tail)?;
    let eocd = (0..=tail.len() - 22)
        .rev()
        .find(|&i| {
            &tail[i..i + 4] == b"PK\x05\x06"
                && i + 22 + usize::from(u16_at(&tail, i + 20)) == tail.len()
        })
        .ok_or_else(malformed)?;
    let end = &tail[eocd..];
    let pos = size - count + eocd as u64;
    let mut locator = [0u8; 20];
    if pos >= 20 {
        exact(file, pos - 20, &mut locator)?;
    }
    let zip64 = &locator[..4] == b"PK\x06\x07";
    let (total, length, offset, boundary) = if zip64 {
        let zpos = u64_at(&locator, 8);
        if u32_at(&locator, 4) != 0
            || u32_at(&locator, 16) != 1
            || zpos.checked_add(56).is_none_or(|n| n > pos - 20)
        {
            return Err(malformed());
        }
        let mut z = [0u8; 56];
        exact(file, zpos, &mut z)?;
        let remainder = u64_at(&z, 4);
        if &z[..4] != b"PK\x06\x06"
            || !(44..=1024 * 1024).contains(&remainder)
            || zpos.checked_add(12 + remainder) != Some(pos - 20)
            || u32_at(&z, 16) != 0
            || u32_at(&z, 20) != 0
            || u64_at(&z, 24) != u64_at(&z, 32)
        {
            return Err(malformed());
        }
        (u64_at(&z, 32), u64_at(&z, 40), u64_at(&z, 48), zpos)
    } else {
        if u16_at(end, 4) != 0 || u16_at(end, 6) != 0 || u16_at(end, 8) != u16_at(end, 10) {
            return Err(malformed());
        }
        (
            u64::from(u16_at(end, 10)),
            u64::from(u32_at(end, 12)),
            u64::from(u32_at(end, 16)),
            pos,
        )
    };
    if total > MAX_RECORDS || length > MAX_DIRECTORY {
        return Err(limit());
    }
    // This inspector accepts single-volume archives with a contiguous directory and no prepended stub.
    if total > length / 46 || offset.checked_add(length) != Some(boundary) {
        return Err(malformed());
    }
    Ok((zip64, offset, length, total))
}

// ZIP's public archive iterator indexes records by raw name, losing earlier duplicates.
// Read only the bounded central directory in its on-disk order (PKWARE APPNOTE 4.3.12).
struct CentralRecord<'a> {
    raw: &'a [u8],
    name: String,
    invalid_name: bool,
    flags: u16,
    header_method: u16,
    method: u16,
    modified: Option<String>,
    crc: u32,
    size: u64,
    compressed: u64,
    offset: u64,
    symlink: bool,
    directory: bool,
    zip64: bool,
}

fn central_record<'a>(data: &mut &'a [u8]) -> Result<CentralRecord<'a>, Error> {
    let header = data.get(..46).ok_or_else(malformed)?;
    if &header[..4] != b"PK\x01\x02" {
        return Err(malformed());
    }
    let name_end = 46 + usize::from(u16_at(header, 28));
    let extra_end = name_end + usize::from(u16_at(header, 30));
    let end = extra_end + usize::from(u16_at(header, 32));
    let record = data.get(..end).ok_or_else(malformed)?;
    *data = &data[end..];
    let raw = &record[46..name_end];
    if raw.len() > 4096 {
        return Err(limit());
    }
    let flags = u16_at(header, 8);
    let header_method = u16_at(header, 10);
    let mut method = header_method;
    let mut size = u64::from(u32_at(header, 24));
    let mut compressed = u64::from(u32_at(header, 20));
    let mut offset = u64::from(u32_at(header, 42));
    let mut disk = u32::from(u16_at(header, 34));
    let needs_64 =
        [size, compressed, offset].contains(&u64::from(u32::MAX)) || disk == u32::from(u16::MAX);
    let mut zip64 = false;
    let mut unicode = None;
    let mut extra = &record[name_end..extra_end];
    while !extra.is_empty() {
        let prefix = extra.get(..4).ok_or_else(malformed)?;
        let length = usize::from(u16_at(prefix, 2));
        let value = extra.get(4..4 + length).ok_or_else(malformed)?;
        extra = &extra[4 + length..];
        match u16_at(prefix, 0) {
            0x0001 if needs_64 && !zip64 => {
                let mut fields = value;
                for number in [&mut size, &mut compressed, &mut offset] {
                    if *number == u64::from(u32::MAX) {
                        *number = u64_at(fields.get(..8).ok_or_else(malformed)?, 0);
                        fields = &fields[8..];
                    }
                }
                if disk == u32::from(u16::MAX) {
                    disk = u32_at(fields.get(..4).ok_or_else(malformed)?, 0);
                }
                zip64 = true;
            }
            0x7075
                if value.len() >= 5
                    && value[0] == 1
                    && crc32fast::hash(raw) == u32_at(value, 1) =>
            {
                unicode = std::str::from_utf8(&value[5..]).ok();
            }
            0x9901 if method == 99 && value.len() == 7 && &value[2..4] == b"AE" => {
                method = u16_at(value, 5);
            }
            _ => {}
        }
    }
    if (needs_64 && !zip64) || disk != 0 {
        return Err(malformed());
    }
    let (name, invalid_name) = if flags & 0x800 != 0 {
        match std::str::from_utf8(raw) {
            Ok(text) => (text.to_owned(), false),
            Err(_) => (String::from_utf8_lossy(raw).into_owned(), true),
        }
    } else if let Some(text) = unicode {
        (text.to_owned(), false)
    } else {
        let cp437: [char; 128] = [
            'Ç', 'ü', 'é', 'â', 'ä', 'à', 'å', 'ç', 'ê', 'ë', 'è', 'ï', 'î', 'ì', 'Ä', 'Å', 'É',
            'æ', 'Æ', 'ô', 'ö', 'ò', 'û', 'ù', 'ÿ', 'Ö', 'Ü', '¢', '£', '¥', '₧', 'ƒ', 'á', 'í',
            'ó', 'ú', 'ñ', 'Ñ', 'ª', 'º', '¿', '⌐', '¬', '½', '¼', '¡', '«', '»', '░', '▒', '▓',
            '│', '┤', '╡', '╢', '╖', '╕', '╣', '║', '╗', '╝', '╜', '╛', '┐', '└', '┴', '┬', '├',
            '─', '┼', '╞', '╟', '╚', '╔', '╩', '╦', '╠', '═', '╬', '╧', '╨', '╤', '╥', '╙', '╘',
            '╒', '╓', '╫', '╪', '┘', '┌', '█', '▄', '▌', '▐', '▀', 'α', 'ß', 'Γ', 'π', 'Σ', 'σ',
            'µ', 'τ', 'Φ', 'Θ', 'Ω', 'δ', '∞', 'φ', 'ε', '∩', '≡', '±', '≥', '≤', '⌠', '⌡', '÷',
            '≈', '°', '∙', '·', '√', 'ⁿ', '²', '■', ' ',
        ];
        (
            raw.iter()
                .map(|&b| {
                    if b < 128 {
                        char::from(b)
                    } else {
                        cp437[usize::from(b - 128)]
                    }
                })
                .collect(),
            false,
        )
    };
    if name.len() > 4096 {
        return Err(limit());
    }
    let mode = if matches!(header[5], 3 | 19) {
        u16_at(header, 40) & 0xf000
    } else {
        0
    };
    let directory = name.ends_with(['/', '\\']) || mode == 0x4000 || header[38] & 0x10 != 0;
    Ok(CentralRecord {
        raw,
        name,
        invalid_name,
        flags,
        header_method,
        method,
        size,
        compressed,
        offset,
        modified: zip::DateTime::try_from_msdos(u16_at(header, 14), u16_at(header, 12))
            .ok()
            .map(|date| date.to_string()),
        crc: u32_at(header, 16),
        symlink: mode == 0xa000,
        directory,
        zip64,
    })
}

fn questionable(path: &str) -> bool {
    let path = path.trim_end_matches(['/', '\\']);
    path.is_empty()
        || path.starts_with(['/', '\\'])
        || path.chars().any(char::is_control)
        || path.split(['/', '\\']).any(|part| {
            let base = part
                .trim_end_matches([' ', '.'])
                .split('.')
                .next()
                .unwrap_or_default()
                .to_ascii_uppercase();
            part.is_empty()
                || part == "."
                || part == ".."
                || part.ends_with([' ', '.'])
                || part.contains([':', '*', '?', '"', '<', '>', '|'])
                || matches!(base.as_str(), "CON" | "PRN" | "AUX" | "NUL")
                || (base.len() == 4
                    && (base.starts_with("COM") || base.starts_with("LPT"))
                    && base.as_bytes()[3].is_ascii_digit())
        })
}

const DESCRIPTOR: u16 = 1 << 3;
const SHARED_FLAGS: u16 =
    (1 << 0) | (1 << 1) | (1 << 2) | (1 << 5) | (1 << 6) | (1 << 11) | (1 << 13);

fn local_aes_method(mut extra: &[u8]) -> Option<u16> {
    while !extra.is_empty() {
        let prefix = extra.get(..4)?;
        let end = 4 + usize::from(u16_at(prefix, 2));
        let value = extra.get(4..end)?;
        if u16_at(prefix, 0) == 0x9901 && value.len() == 7 && &value[2..4] == b"AE" {
            return Some(u16_at(value, 5));
        }
        extra = &extra[end..];
    }
    None
}

fn local_size_fields(header: &[u8; 30], mut extra: &[u8]) -> Option<(u64, u64)> {
    let size = u32_at(header, 22);
    let compressed = u32_at(header, 18);
    if size != u32::MAX && compressed != u32::MAX {
        return Some((size.into(), compressed.into()));
    }
    while !extra.is_empty() {
        let prefix = extra.get(..4)?;
        let end = 4 + usize::from(u16_at(prefix, 2));
        let value = extra.get(4..end)?;
        if u16_at(prefix, 0) == 1 {
            // Local ZIP64 sizes are stored together, uncompressed first.
            return (value.len() >= 16).then(|| {
                (
                    if size == u32::MAX {
                        u64_at(value, 0)
                    } else {
                        size.into()
                    },
                    if compressed == u32::MAX {
                        u64_at(value, 8)
                    } else {
                        compressed.into()
                    },
                )
            });
        }
        extra = &extra[end..];
    }
    None
}

fn local_warnings(
    record: &CentralRecord<'_>,
    header: &[u8; 30],
    raw: &[u8],
    extra: &[u8],
    warnings: &mut Vec<&'static str>,
) {
    let local_flags = u16_at(header, 6);
    if raw != record.raw {
        warnings.push("Имя в локальном заголовке отличается");
    }
    if (local_flags ^ record.flags) & SHARED_FLAGS != 0 {
        warnings.push("Флаги локального и центрального заголовков расходятся");
    }
    if u16_at(header, 8) != record.header_method {
        warnings.push("Метод сжатия в локальном заголовке отличается");
    }
    if record.header_method == 99
        && record.method != 99
        && local_aes_method(extra) != Some(record.method)
    {
        warnings.push("Метод сжатия в полях AES расходится");
    }
    if (local_flags ^ record.flags) & DESCRIPTOR != 0 {
        warnings.push("Признак Data Descriptor расходится");
    }
    if (local_flags | record.flags) & DESCRIPTOR == 0 {
        if local_size_fields(header, extra) != Some((record.size, record.compressed))
            || u32_at(header, 14) != record.crc
        {
            warnings.push("Размер или CRC в локальном заголовке отличается");
        }
    }
}

pub(super) fn inspect(
    mut file: File,
    path: &Path,
    stamp: Stamp,
    ticket: &Ticket,
) -> Result<Done<Archive>, Error> {
    let start = Instant::now();
    ticket.progress("Чтение центрального каталога ZIP", None);
    let (mut zip64, central, length, count) = directory(&mut file, stamp.size)?;
    let mut buffer = vec![0; length as usize];
    exact(&mut file, central, &mut buffer)?;
    let mut central_data = buffer.as_slice();
    let mut raw_names = HashSet::new();
    let mut path_keys = HashMap::new();
    let mut records = Vec::with_capacity(count as usize);
    let mut original = 0u128;
    let mut compressed = 0u128;
    let mut directories = 0usize;
    let mut encrypted = 0usize;
    let mut warnings = 0usize;
    let mut duplicates = false;
    let mut progress = None;
    let mut ranges = Vec::new();
    let mut budget: usize = 64 * 1024 * 1024 - buffer.len();
    for id in 0..count {
        files::cancelled(ticket)?;
        let record = central_record(&mut central_data)?;
        let name = &record.name;
        duplicates |= !raw_names.insert(record.raw);
        zip64 |= record.zip64;
        let normalized = name.replace('\\', "/");
        let display_name = normalized
            .trim_end_matches('/')
            .rsplit('/')
            .next()
            .unwrap_or_default()
            .to_owned();
        let dir = record.directory;
        let enc = record.flags & 1 != 0;
        let (us, cs) = (record.size, record.compressed);
        let method = match record.method {
            0 => "Stored".to_owned(),
            8 => "Deflate".to_owned(),
            9 => "Deflate64".to_owned(),
            12 => "BZIP2".to_owned(),
            14 => "LZMA".to_owned(),
            93 => "Zstandard".to_owned(),
            95 => "XZ".to_owned(),
            98 => "PPMd".to_owned(),
            method => format!("#{method}"),
        };
        let crc = format!("{:08X}", record.crc);
        let mut problems = Vec::new();
        if record.invalid_name || questionable(name) {
            problems.push("Некорректный путь");
        }
        let key = normalized.trim_end_matches('/').to_lowercase();
        let kinds = path_keys.entry(key).or_insert(0u8);
        if *kinds != 0 {
            problems.push("Совпадение пути");
        }
        *kinds |= if dir { 2 } else { 1 };
        if record.symlink {
            problems.push("Символьная ссылка");
        }
        if us > 64 * 1024 * 1024 * 1024 || (us > 64 * 1024 * 1024 && us / cs.max(1) > 1000) {
            problems.push("Аномальный заявленный размер");
        }
        if dir && (us != 0 || cs != 0) {
            problems.push("Ненулевой размер каталога");
        }

        let mut header = [0; 30];
        let offset = record.offset;
        if offset.checked_add(30).is_none_or(|end| end > central) {
            return Err(malformed());
        }
        exact(&mut file, offset, &mut header)?;
        let n = usize::from(u16_at(&header, 26));
        let extra_len = usize::from(u16_at(&header, 28));
        let data = offset + 30 + n as u64 + extra_len as u64;
        if &header[..4] != b"PK\x03\x04" || data.checked_add(cs).is_none_or(|end| end > central) {
            return Err(malformed());
        }
        zip64 |= u32_at(&header, 18) == u32::MAX || u32_at(&header, 22) == u32::MAX;
        let read_extra = record.header_method == 99
            || (u16_at(&header, 6) | record.flags) & DESCRIPTOR == 0
                && (u32_at(&header, 18) == u32::MAX || u32_at(&header, 22) == u32::MAX);
        let length = n + if read_extra { extra_len } else { 0 };
        budget = budget.checked_sub(30 + length).ok_or_else(limit)?;
        let mut fields = vec![0; length];
        exact(&mut file, offset + 30, &mut fields)?;
        local_warnings(&record, &header, &fields[..n], &fields[n..], &mut problems);
        ranges.push((offset, data + cs));
        warnings += problems.len();
        directories += usize::from(dir);
        encrypted += usize::from(enc);
        if !dir {
            original += u128::from(us);
            compressed += u128::from(cs);
        }
        records.push(Entry {
            id,
            name: display_name,
            path: normalized,
            size: us.to_string(),
            compressed: cs.to_string(),
            ratio: (us > 0).then(|| 100.0 * (1.0 - cs as f64 / us as f64)),
            crc32: crc,
            modified: record.modified,
            method,
            encrypted: enc,
            directory: dir,
            warnings: problems,
            size_order: us,
        });
        let percent = Some((id * 99 / count) as u8);
        if percent != progress {
            progress = percent;
            ticket.progress("Проверка заголовков ZIP", progress);
        }
    }
    if !central_data.is_empty()
        && !(central_data.len() >= 6
            && &central_data[..4] == b"PK\x05\x05"
            && usize::from(u16_at(central_data, 4)) + 6 == central_data.len())
    {
        return Err(malformed());
    }
    for entry in &mut records {
        files::cancelled(ticket)?;
        let key = entry.path.trim_end_matches('/').to_lowercase();
        let direct = path_keys.get(&key).copied() == Some(3);
        let has_file_parent = key
            .match_indices('/')
            .any(|(i, _)| path_keys.get(&key[..i]).is_some_and(|kind| kind & 1 != 0));
        if direct || has_file_parent {
            entry.warnings.push("Конфликт файла и каталога");
            warnings += 1;
        }
    }
    ranges.sort_unstable();
    warnings += ranges
        .windows(2)
        .filter(|pair| pair[0].1 > pair[1].0)
        .count();
    files::verify(&file, stamp)?;
    ticket.freeze("Публикация списка ZIP")?;
    let summary = Summary {
        result_id: ticket.id().into(),
        indexed_source: false,
        name: path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned(),
        archive_size: stamp.size,
        files: records.len() - directories,
        directories,
        declared_entries: count,
        declared_bytes: original.to_string(),
        compressed_bytes: compressed.to_string(),
        ratio: (original > 0).then(|| 100.0 * (1.0 - compressed as f64 / original as f64)),
        encrypted,
        zip64,
        duplicate_names: duplicates,
        warnings,
        elapsed_ms: start.elapsed().as_millis(),
    };
    let result = Outcome::counts(
        "Центральный каталог ZIP изучен без распаковки.",
        records.len() as u64,
        warnings as u64,
        None,
    );
    let warnings = if warnings > 0 {
        vec!["Обнаружены предупреждения структуры ZIP.".into()]
    } else {
        Vec::new()
    };
    Ok(Done {
        value: Archive {
            summary,
            entries: records,
        },
        result,
        warnings,
    })
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Sort {
    Name,
    Size,
    Compressed,
}
#[derive(Deserialize)]
pub(crate) struct Filter {
    query: String,
    extension: String,
    folder: String,
    offset: usize,
    sort: Sort,
}
#[derive(Serialize)]
pub(crate) struct Page {
    entries: Vec<Entry>,
    total: usize,
}

impl Archive {
    pub(super) fn page(&self, filter: Filter) -> Result<Page, Error> {
        if filter.query.len() > 512
            || filter.extension.len() > 50
            || filter.folder.len() > 4096
            || filter.offset > MAX_RECORDS as usize
        {
            return Err(Error::invalid(SOURCE, "Недопустимый фильтр ZIP."));
        }
        let query = filter.query.trim().to_lowercase();
        let extension = filter
            .extension
            .trim()
            .trim_start_matches('.')
            .to_lowercase();
        let prefix = format!("{}/", filter.folder.trim_matches('/'));
        let mut entries: Vec<_> = self
            .entries
            .iter()
            .filter(|e| {
                (filter.folder.is_empty() || e.path.starts_with(&prefix))
                    && (query.is_empty() || e.path.to_lowercase().contains(&query))
                    && (extension.is_empty()
                        || e.name
                            .rsplit_once('.')
                            .is_some_and(|(_, ext)| ext.eq_ignore_ascii_case(&extension)))
            })
            .collect();
        entries.sort_unstable_by(|a, b| {
            (match filter.sort {
                Sort::Name => a.path.cmp(&b.path),
                Sort::Size => b
                    .size_order
                    .cmp(&a.size_order)
                    .then_with(|| a.path.cmp(&b.path)),
                Sort::Compressed => b
                    .compressed
                    .len()
                    .cmp(&a.compressed.len())
                    .then_with(|| b.compressed.cmp(&a.compressed))
                    .then_with(|| a.path.cmp(&b.path)),
            })
            .then_with(|| a.id.cmp(&b.id))
        });
        Ok(Page {
            total: entries.len(),
            entries: entries
                .into_iter()
                .skip(filter.offset)
                .take(32)
                .cloned()
                .collect(),
        })
    }
    pub(super) fn export(&self, ticket: &Ticket, output: &mut impl Write) -> Result<(), Error> {
        if self.summary.indexed_source {
            files::write_index_scope(output)?;
        }
        csv(
            output,
            &[
                "ID записи",
                "Путь",
                "Исходный размер",
                "Сжатый размер",
                "Заявленный CRC32",
                "Изменён",
                "Метод",
                "Шифрование",
                "Предупреждения",
            ],
        )?;
        for row in &self.entries {
            files::cancelled(ticket)?;
            csv(
                output,
                &[
                    &row.id.to_string(),
                    &row.path,
                    &row.size,
                    &row.compressed,
                    &row.crc32,
                    row.modified.as_deref().unwrap_or_default(),
                    &row.method,
                    if row.encrypted { "Да" } else { "Нет" },
                    &row.warnings.join(" / "),
                ],
            )?;
        }
        Ok(())
    }
}

#[test]
fn rejects_unsafe_archive_paths() {
    for name in [
        "../outside",
        "C:x",
        "/tmp",
        "folder/../bad",
        "share\\\\..\\\\bad",
        "CON.txt",
        "file:stream",
        "folder//data",
    ] {
        assert!(questionable(name), "{name}");
    }
    assert!(!questionable("фото/кот.png"));
}

#[test]
fn central_records_preserve_duplicate_members_in_original_order() {
    let mut directory = Vec::new();
    for crc in [7u32, 7, 8] {
        let mut header = [0u8; 46];
        header[..4].copy_from_slice(b"PK\x01\x02");
        header[16..20].copy_from_slice(&crc.to_le_bytes());
        header[28..30].copy_from_slice(&5u16.to_le_bytes());
        directory.extend_from_slice(&header);
        directory.extend_from_slice(b"a.txt");
    }
    let mut remaining = directory.as_slice();
    for crc in [7, 7, 8] {
        let entry = central_record(&mut remaining).unwrap();
        assert_eq!(entry.name, "a.txt");
        assert_eq!(entry.crc, crc);
    }
    assert!(remaining.is_empty());
}

#[test]
fn zip_header_checks_methods_flags_and_streamed_or_zip64_sizes() {
    let central = CentralRecord {
        raw: b"sample.txt",
        name: "sample.txt".into(),
        invalid_name: false,
        flags: 0,
        header_method: 99,
        method: 8,
        modified: None,
        crc: 17,
        size: 11,
        compressed: 7,
        offset: 0,
        symlink: false,
        directory: false,
        zip64: false,
    };
    let mut local = [0; 30];
    local[8..10].copy_from_slice(&99u16.to_le_bytes());
    local[14..18].copy_from_slice(&17u32.to_le_bytes());
    local[18..22].copy_from_slice(&7u32.to_le_bytes());
    local[22..26].copy_from_slice(&11u32.to_le_bytes());
    let warnings = |entry: &CentralRecord<'_>, header: &[u8; 30], extra: &[u8]| {
        let mut out = vec![];
        local_warnings(entry, header, b"sample.txt", extra, &mut out);
        out
    };
    let aes = [0x01, 0x99, 7, 0, 2, 0, b'A', b'E', 3, 8, 0];
    assert!(warnings(&central, &local, &aes).is_empty());
    let mut wrong_aes = aes;
    wrong_aes[9] = 0;
    assert_eq!(warnings(&central, &local, &wrong_aes).len(), 1);
    local[8..10].copy_from_slice(&8u16.to_le_bytes());
    local[6..8].copy_from_slice(&(DESCRIPTOR | (1 << 11)).to_le_bytes());
    assert_eq!(warnings(&central, &local, &aes).len(), 3);

    local[8..10].copy_from_slice(&99u16.to_le_bytes());
    local[6..8].copy_from_slice(&DESCRIPTOR.to_le_bytes());
    local[14..26].fill(0);
    let streamed = CentralRecord {
        flags: DESCRIPTOR,
        ..central
    };
    assert!(warnings(&streamed, &local, &aes).is_empty());

    let zip64 = CentralRecord {
        flags: 0,
        zip64: true,
        ..streamed
    };
    local[6..8].fill(0);
    local[14..18].copy_from_slice(&17u32.to_le_bytes());
    local[18..26].fill(255);
    let mut extra = vec![1, 0, 16, 0];
    extra.extend_from_slice(&11u64.to_le_bytes());
    extra.extend_from_slice(&7u64.to_le_bytes());
    extra.extend_from_slice(&aes);
    assert!(warnings(&zip64, &local, &extra).is_empty());
    extra[4] = 12;
    assert_eq!(warnings(&zip64, &local, &extra).len(), 1);
}
