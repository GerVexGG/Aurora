use super::files::SOURCE;
use crate::aurora_core::contracts::{Category, Error};
use serde::{Deserialize, Serialize};
use std::time::{Duration, Instant};

pub(super) const MAX_BYTES: u64 = 4 * 1024 * 1024;
const MAX_LINES: usize = 100_000;
const MAX_LINE: usize = 16 * 1024;
const OUTPUT_LINES: usize = 1200;
const OUTPUT_BYTES: usize = 256 * 1024;

#[derive(Clone, Copy, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Encoding {
    #[default]
    Auto,
    Utf8,
    Utf16Le,
    Utf16Be,
    Windows1251,
}
#[derive(Default, Deserialize)]
#[serde(default)]
pub(crate) struct Options {
    pub(super) left_encoding: Encoding,
    pub(super) right_encoding: Encoding,
    spaces: bool,
    case: bool,
    line_endings: bool,
}
#[derive(Clone, Serialize)]
pub(crate) struct Line {
    tag: &'static str,
    old: Option<usize>,
    new: Option<usize>,
    value: String,
}
#[derive(Clone, Serialize)]
pub(crate) struct TextResult {
    pub(super) lines: Vec<Line>,
    pub(crate) equivalent: bool,
    pub(crate) added: usize,
    pub(crate) removed: usize,
    pub(crate) truncated: bool,
    pub(crate) approximate: bool,
}

fn invalid() -> Error {
    Error::invalid(
        SOURCE,
        "Файл содержит двоичные данные или не соответствует выбранной кодировке.",
    )
}
pub(super) fn limit() -> Error {
    Error::new(
        "text_limit",
        Category::Unsupported,
        SOURCE,
        "Текст превышает лимит: 4 МиБ, 100 000 строк, 16 КиБ на строку.",
    )
}

fn decode(raw: &[u8], encoding: Encoding) -> Result<String, Error> {
    let (encoding, raw) = match encoding {
        Encoding::Auto | Encoding::Utf8 if raw.starts_with(b"\xef\xbb\xbf") => {
            (encoding_rs::UTF_8, &raw[3..])
        }
        Encoding::Auto | Encoding::Utf16Le if raw.starts_with(b"\xff\xfe") => {
            (encoding_rs::UTF_16LE, &raw[2..])
        }
        Encoding::Auto | Encoding::Utf16Be if raw.starts_with(b"\xfe\xff") => {
            (encoding_rs::UTF_16BE, &raw[2..])
        }
        Encoding::Auto | Encoding::Utf8 => (encoding_rs::UTF_8, raw),
        Encoding::Utf16Le => (encoding_rs::UTF_16LE, raw),
        Encoding::Utf16Be => (encoding_rs::UTF_16BE, raw),
        Encoding::Windows1251 => (encoding_rs::WINDOWS_1251, raw),
    };
    let result = encoding
        .decode_without_bom_handling_and_without_replacement(raw)
        .ok_or_else(invalid)?;
    if result
        .chars()
        .any(|c| c.is_control() && !matches!(c, '\t' | '\n' | '\r' | '\x0c'))
    {
        return Err(invalid());
    }
    Ok(result.into_owned())
}

pub(super) fn compare(
    left: &[u8],
    right: &[u8],
    options: Options,
    ticket: &crate::aurora_core::operations::Ticket,
) -> Result<TextResult, Error> {
    compare_with(left, right, options, || super::files::cancelled(ticket))
}

pub(crate) fn compare_with(
    left: &[u8],
    right: &[u8],
    options: Options,
    check: impl Fn() -> Result<(), Error>,
) -> Result<TextResult, Error> {
    let left = decode(left, options.left_encoding)?;
    let right = decode(right, options.right_encoding)?;
    let left: Vec<_> = left.split_inclusive('\n').collect();
    let right: Vec<_> = right.split_inclusive('\n').collect();
    if left.len().max(right.len()) > MAX_LINES
        || left.iter().chain(&right).any(|line| line.len() > MAX_LINE)
    {
        return Err(limit());
    }
    let normalize = |line: &str| {
        let (body, ending) = if let Some(body) = line.strip_suffix("\r\n") {
            (body, if options.line_endings { "\n" } else { "\r\n" })
        } else if let Some(body) = line.strip_suffix('\n') {
            (body, "\n")
        } else {
            (line, "")
        };
        let body = if options.spaces {
            body.chars().filter(|c| !c.is_whitespace()).collect()
        } else {
            body.to_owned()
        };
        let mut result = if options.case {
            body.to_lowercase()
        } else {
            body
        };
        result.push_str(ending);
        result
    };
    let mut keys_left = Vec::with_capacity(left.len());
    let mut keys_right = Vec::with_capacity(right.len());
    for (source, keys) in [(&left, &mut keys_left), (&right, &mut keys_right)] {
        for (index, line) in source.iter().enumerate() {
            if index.is_multiple_of(256) {
                check()?;
            }
            keys.push(normalize(line));
        }
    }
    let mut result = TextResult {
        equivalent: keys_left == keys_right,
        lines: Vec::new(),
        added: 0,
        removed: 0,
        truncated: false,
        approximate: false,
    };
    check()?;
    if result.equivalent {
        return Ok(result);
    }
    let left_ref: Vec<_> = keys_left.iter().map(String::as_str).collect();
    let right_ref: Vec<_> = keys_right.iter().map(String::as_str).collect();
    let deadline = Instant::now() + Duration::from_millis(750);
    let diff = similar::TextDiff::configure()
        .algorithm(similar::Algorithm::Patience)
        .deadline(deadline)
        .diff_slices(&left_ref, &right_ref);
    result.approximate = Instant::now() >= deadline;
    let mut output_bytes = 0usize;
    for (i, op) in diff.grouped_ops(3).into_iter().enumerate() {
        check()?;
        if i > 0 && result.lines.len() < OUTPUT_LINES && !result.truncated {
            result.lines.push(Line {
                tag: "gap",
                old: None,
                new: None,
                value: String::new(),
            });
        }
        for op in op {
            for change in diff.iter_changes(&op) {
                use similar::ChangeTag;
                let old = change.old_index();
                let new = change.new_index();
                let tag = match change.tag() {
                    ChangeTag::Equal => "equal",
                    ChangeTag::Delete => {
                        result.removed += 1;
                        "delete"
                    }
                    ChangeTag::Insert => {
                        result.added += 1;
                        "insert"
                    }
                };
                let line = old
                    .map(|i| left[i])
                    .or_else(|| new.map(|i| right[i]))
                    .unwrap_or_default();
                if result.lines.len() >= OUTPUT_LINES || output_bytes + line.len() > OUTPUT_BYTES {
                    result.truncated = true;
                } else if !result.truncated {
                    output_bytes += line.len();
                    result.lines.push(Line {
                        tag,
                        old: old.map(|i| i + 1),
                        new: new.map(|i| i + 1),
                        value: line.into(),
                    });
                }
            }
        }
    }
    Ok(result)
}

impl TextResult {
    pub(super) fn export(&self, output: &mut impl std::io::Write) -> Result<(), Error> {
        use crate::aurora_core::reports::write_csv_record as csv;
        csv(
            output,
            &[
                "Совпадение по выбранным правилам",
                if self.equivalent { "Да" } else { "Нет" },
            ],
        )?;
        csv(output, &["Действие", "Строка A", "Строка B", "Текст"])?;
        for line in &self.lines {
            csv(
                output,
                &[
                    line.tag,
                    &line.old.map(|n| n.to_string()).unwrap_or_default(),
                    &line.new.map(|n| n.to_string()).unwrap_or_default(),
                    &line.value,
                ],
            )?;
        }
        Ok(())
    }
}

#[test]
fn normalized_equivalence_is_independent_of_byte_equality_and_diff_rendering() {
    let cases = [
        (
            b"Foo".as_slice(),
            b"foo".as_slice(),
            Options {
                case: true,
                ..Default::default()
            },
        ),
        (
            b"a b".as_slice(),
            b"ab".as_slice(),
            Options {
                spaces: true,
                ..Default::default()
            },
        ),
        (
            b"a\r\n".as_slice(),
            b"a\n".as_slice(),
            Options {
                line_endings: true,
                ..Default::default()
            },
        ),
        (
            "Я".as_bytes(),
            &[0xff, 0xfe, 0x2f, 0x04],
            Options::default(),
        ),
    ];
    for (a, b, options) in cases {
        let result = compare_with(a, b, options, || Ok(())).unwrap();
        assert_ne!(a, b);
        assert!(result.equivalent);
        assert!(result.lines.is_empty() && !result.truncated && !result.approximate);
        let mut csv = Vec::new();
        result.export(&mut csv).unwrap();
        assert!(String::from_utf8(csv).unwrap().contains("Да"));
    }
    assert!(
        compare_with(b"a", b"a", Options::default(), || Ok(()))
            .unwrap()
            .equivalent
    );
    assert!(
        !compare_with(b"a", b"b", Options::default(), || Ok(()))
            .unwrap()
            .equivalent
    );
    assert!(
        !compare_with(b"a\r\n", b"a\n", Options::default(), || Ok(()))
            .unwrap()
            .equivalent
    );
}
