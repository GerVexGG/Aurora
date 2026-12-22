use super::{
    files::{self, Stamp},
    image_hash::{self, Format},
};
use crate::aurora_core::{contracts::Error, reports::write_csv_record};
use image::ImageDecoder;
use serde::Serialize;
use std::{
    cell::Cell,
    fs::File,
    io::{Read, Seek, Write},
    time::{SystemTime, UNIX_EPOCH},
};

const MAX_META: usize = 4 * 1024 * 1024;
const MAX_RAW_TAGS: usize = 128;
const MAX_VALUE: usize = 512;

#[derive(Serialize)]
pub(crate) struct Field {
    name: String,
    value: String,
}
#[derive(Serialize)]
pub(crate) struct Metadata {
    format: Format,
    width: u32,
    height: u32,
    decoded_bits_per_pixel: u16,
    created: Option<u64>,
    modified: Option<u64>,
    icc_bytes: Option<usize>,
    orientation: Option<u32>,
    status: &'static str,
    fields: Vec<Field>,
    raw: Vec<Field>,
    xmp: Option<String>,
    iptc: Option<String>,
}
fn timestamp(time: std::io::Result<SystemTime>) -> Option<u64> {
    time.ok()?
        .duration_since(UNIX_EPOCH)
        .ok()
        .map(|d| d.as_millis() as u64)
}
fn truncate(value: &str, limit: usize) -> String {
    let mut chars = value.chars();
    let mut result: String = chars.by_ref().take(limit).collect();
    if chars.next().is_some() {
        result.push('…');
    }
    result
}

fn block(value: image::ImageResult<Option<Vec<u8>>>, partial: &Cell<bool>) -> Option<Vec<u8>> {
    match value {
        Ok(Some(data)) if data.len() <= MAX_META => Some(data),
        Ok(None) => None,
        _ => {
            partial.set(true);
            None
        }
    }
}

fn exact_tag(field: &exif::Field, document: &exif::Exif) -> String {
    use exif::Value;
    let count = match &field.value {
        Value::Ascii(values) => values.iter().map(Vec::len).sum(),
        Value::Byte(values) => values.len(),
        Value::Short(values) => values.len(),
        Value::Long(values) => values.len(),
        Value::Rational(values) => values.len(),
        Value::SByte(values) => values.len(),
        Value::Undefined(values, _) => values.len(),
        Value::SShort(values) => values.len(),
        Value::SLong(values) => values.len(),
        Value::SRational(values) => values.len(),
        Value::Float(values) => values.len(),
        Value::Double(values) => values.len(),
        Value::Unknown(_, _, _) => 0,
    };
    if count > 256 {
        return format!("{count} значений · показ ограничен");
    }
    truncate(
        &field.display_value().with_unit(document).to_string(),
        MAX_VALUE,
    )
}

pub(super) fn inspect(file: &File, stamp: Stamp) -> Result<Metadata, Error> {
    use exif::Tag;
    let stat = file.metadata().map_err(|e| files::file_error(&e))?;
    let (format, mut decoder) = image_hash::decoder(file, stamp.size)?;
    let (width, height) = decoder.dimensions();
    let decoded_bits_per_pixel = decoder.color_type().bits_per_pixel();
    let partial = Cell::new(false);
    let icc_bytes = block(decoder.icc_profile(), &partial).map(|bytes| bytes.len());
    let xmp = block(decoder.xmp_metadata(), &partial).map(|value| {
        if value.len() > 4096 {
            partial.set(true);
        }
        truncate(
            &String::from_utf8_lossy(&value[..value.len().min(4096)]),
            4096,
        )
    });
    let iptc = block(decoder.iptc_metadata(), &partial).map(|value| {
        if value.len() > 256 {
            partial.set(true);
        }
        let mut output = String::new();
        for byte in value.iter().take(256) {
            use std::fmt::Write as _;
            let _ = write!(output, "{byte:02x} ");
        }
        output
    });
    let exif = block(decoder.exif_metadata(), &partial);
    let tiff_orientation = if format == Format::Tiff {
        decoder
            .orientation()
            .ok()
            .map(|value| u32::from(value.to_exif()))
            .filter(|value| *value != 1)
    } else {
        None
    };
    drop(decoder);

    let exif = if format == Format::Tiff {
        if stamp.size > MAX_META as u64 {
            partial.set(true);
            None
        } else {
            let mut input = file;
            input.rewind().map_err(|e| files::file_error(&e))?;
            let mut bytes = Vec::with_capacity(stamp.size as usize);
            input
                .take(MAX_META as u64 + 1)
                .read_to_end(&mut bytes)
                .map_err(|e| files::file_error(&e))?;
            Some(bytes)
        }
    } else {
        exif
    };
    let document = exif.and_then(|value| {
        exif::Reader::new()
            .continue_on_error(true)
            .read_raw(value)
            .or_else(|error| error.distill_partial_result(|_| partial.set(true)))
            .map_err(|_| partial.set(true))
            .ok()
    });
    let mut metadata = Metadata {
        format,
        width,
        height,
        decoded_bits_per_pixel,
        created: timestamp(stat.created()),
        modified: stamp.modified,
        icc_bytes,
        orientation: tiff_orientation,
        status: "absent",
        fields: Vec::new(),
        raw: Vec::new(),
        xmp,
        iptc,
    };
    if let Some(document) = &document {
        metadata.orientation = document
            .get_field(Tag::Orientation, exif::In::PRIMARY)
            .and_then(|field| field.value.get_uint(0))
            .or(tiff_orientation);
        for (tag, label) in [
            (Tag::Make, "Производитель"),
            (Tag::Model, "Камера"),
            (Tag::LensModel, "Объектив"),
            (Tag::FocalLength, "Фокусное расстояние"),
            (Tag::PhotographicSensitivity, "ISO"),
            (Tag::ExposureTime, "Выдержка"),
            (Tag::FNumber, "Диафрагма"),
            (Tag::ExposureBiasValue, "Коррекция экспозиции"),
            (Tag::ExposureProgram, "Программа экспозиции"),
            (Tag::Flash, "Вспышка"),
            (Tag::DateTimeOriginal, "Дата съёмки"),
            (Tag::Software, "ПО"),
            (Tag::Artist, "Автор"),
            (Tag::Copyright, "Copyright"),
            (Tag::ImageDescription, "Описание"),
            (Tag::GPSLatitude, "GPS · широта"),
            (Tag::GPSLongitude, "GPS · долгота"),
            (Tag::GPSAltitude, "GPS · высота"),
        ] {
            if let Some(field) = document.get_field(tag, exif::In::PRIMARY) {
                metadata.fields.push(Field {
                    name: label.into(),
                    value: exact_tag(field, document),
                });
            }
        }
        for field in document.fields().take(MAX_RAW_TAGS + 1) {
            if metadata.raw.len() == MAX_RAW_TAGS {
                partial.set(true);
                break;
            }
            metadata.raw.push(Field {
                name: format!(
                    "{:?} · 0x{:04X} · IFD {}",
                    field.tag.context(),
                    field.tag.number(),
                    field.ifd_num
                ),
                value: exact_tag(field, document),
            });
        }
    }
    let present = !metadata.raw.is_empty()
        || metadata.xmp.is_some()
        || metadata.iptc.is_some()
        || metadata.icc_bytes.is_some()
        || metadata.orientation.is_some();
    metadata.status = match (present, partial.get()) {
        (true, false) => "ok",
        (true, true) => "partial",
        (false, true) => "read_error",
        (false, false) => "absent",
    };
    files::verify(file, stamp)?;
    Ok(metadata)
}

impl Metadata {
    pub(super) fn export(&self, sensitive: bool, output: &mut impl Write) -> Result<(), Error> {
        write_csv_record(output, &["Поле", "Значение"])?;
        for (key, value) in [
            ("Формат", self.format.label().to_owned()),
            ("Ширина", self.width.to_string()),
            ("Высота", self.height.to_string()),
            (
                "Бит на пиксель после декодирования",
                self.decoded_bits_per_pixel.to_string(),
            ),
            (
                "Создан, Unix мс",
                self.created
                    .map(|value| value.to_string())
                    .unwrap_or_default(),
            ),
            (
                "Изменён, Unix мс",
                self.modified
                    .map(|value| value.to_string())
                    .unwrap_or_default(),
            ),
            (
                "Ориентация EXIF",
                self.orientation
                    .map(|value| value.to_string())
                    .unwrap_or_default(),
            ),
            (
                "ICC, байт",
                self.icc_bytes
                    .map(|value| value.to_string())
                    .unwrap_or_default(),
            ),
        ] {
            write_csv_record(output, &[key, &value])?;
        }
        if sensitive {
            for field in self.fields.iter().chain(&self.raw) {
                write_csv_record(output, &[&field.name, &field.value])?;
            }
            if let Some(xmp) = &self.xmp {
                write_csv_record(output, &["XMP", xmp])?;
            }
            if let Some(iptc) = &self.iptc {
                write_csv_record(output, &["IPTC (hex)", iptc])?;
            }
        }
        Ok(())
    }
}
