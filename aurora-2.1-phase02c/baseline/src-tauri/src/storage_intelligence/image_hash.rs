use super::files::{SOURCE, Stamp, file_error, verify};
use crate::aurora_core::contracts::{Category, Error};
use image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader, Limits, imageops::FilterType};
use serde::{Deserialize, Serialize};
use std::{fs::File, io::BufReader, path::Path, sync::Mutex};

const ENCODED: u64 = 24 * 1024 * 1024;
const PIXELS: u64 = 16_000_000;
pub(super) const VERSION: u8 = 1;
// Keep on-demand decodes serialized with background decoding.
static DECODER: Mutex<()> = Mutex::new(());

#[derive(Clone, Copy, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "UPPERCASE")]
pub(crate) enum Format {
    Jpeg,
    Png,
    Webp,
    Bmp,
    Gif,
    Tiff,
}

impl Format {
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Jpeg => "JPEG",
            Self::Png => "PNG",
            Self::Webp => "WebP",
            Self::Bmp => "BMP",
            Self::Gif => "GIF",
            Self::Tiff => "TIFF",
        }
    }
}

pub(super) fn candidate(path: &Path) -> bool {
    path.extension()
        .and_then(|value| value.to_str())
        .is_some_and(|value| {
            [
                "jpg", "jpeg", "jfif", "png", "apng", "webp", "bmp", "gif", "tif", "tiff",
            ]
            .iter()
            .any(|ext| value.eq_ignore_ascii_case(ext))
        })
}

pub(super) fn limit() -> Error {
    Error::new(
        "image_limit",
        Category::Unsupported,
        SOURCE,
        "Изображение превышает лимит размера или памяти.",
    )
}

pub(super) fn decode_error(error: image::ImageError) -> Error {
    match error {
        image::ImageError::IoError(ref io) if io.kind() != std::io::ErrorKind::UnexpectedEof => {
            file_error(io)
        }
        image::ImageError::Limits(_) => limit(),
        image::ImageError::Unsupported(_) => unsupported(),
        _ => damaged(),
    }
}
fn damaged() -> Error {
    Error::new(
        "image_read",
        Category::PartialFailure,
        SOURCE,
        "Не удалось прочитать изображение.",
    )
}
fn unsupported() -> Error {
    Error::new(
        "image_unsupported",
        Category::Unsupported,
        SOURCE,
        "Формат изображения не поддерживается.",
    )
}

pub(super) fn guarded<T>(action: impl FnOnce() -> Result<T, Error>) -> Result<T, Error> {
    let _guard = DECODER.lock().map_err(|_| damaged())?;
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(action))
        .unwrap_or_else(|_| Err(damaged()))
}

pub(super) fn decoder(file: &File, size: u64) -> Result<(Format, impl ImageDecoder + '_), Error> {
    if size > ENCODED {
        return Err(limit());
    }
    let mut reader = ImageReader::new(BufReader::new(file))
        .with_guessed_format()
        .map_err(|e| file_error(&e))?;
    let format = match reader.format() {
        Some(ImageFormat::Jpeg) => Format::Jpeg,
        Some(ImageFormat::Png) => Format::Png,
        Some(ImageFormat::WebP) => Format::Webp,
        Some(ImageFormat::Bmp) => Format::Bmp,
        Some(ImageFormat::Gif) => Format::Gif,
        Some(ImageFormat::Tiff) => Format::Tiff,
        _ => return Err(unsupported()),
    };
    let mut limits = Limits::default();
    limits.max_image_width = Some(8192);
    limits.max_image_height = Some(8192);
    limits.max_alloc = Some(96 * 1024 * 1024);
    reader.limits(limits);
    let decoder = reader.into_decoder().map_err(decode_error)?;
    let (w, h) = decoder.dimensions();
    if w == 0
        || h == 0
        || w > 8192
        || h > 8192
        || u64::from(w) * u64::from(h) > PIXELS
        || decoder.total_bytes() > 64 * 1024 * 1024
    {
        return Err(limit());
    }
    Ok((format, decoder))
}

pub(super) fn pixels(file: &File, stamp: Stamp) -> Result<(Format, DynamicImage), Error> {
    let (format, mut decoder) = decoder(file, stamp.size)?;
    let orientation = decoder.orientation().map_err(decode_error)?;
    let mut pixels = DynamicImage::from_decoder(decoder).map_err(decode_error)?;
    pixels.apply_orientation(orientation);
    verify(file, stamp)?;
    Ok((format, pixels))
}

pub(super) fn dhash(pixels: &DynamicImage) -> u128 {
    // Premultiply onto neutral gray before resizing to keep hidden RGB out of the hash.
    let gray = match pixels {
        DynamicImage::ImageRgba8(image) => alpha_gray(image),
        DynamicImage::ImageRgba16(_)
        | DynamicImage::ImageLumaA8(_)
        | DynamicImage::ImageLumaA16(_)
        | DynamicImage::ImageRgba32F(_) => alpha_gray(&pixels.to_rgba8()),
        image => image.to_luma8(),
    };
    let small = image::imageops::resize(&gray, 9, 9, FilterType::Triangle);
    let mut bits = 0;
    for y in 0..8 {
        for x in 0..8 {
            let p = small.get_pixel(x, y)[0];
            bits = (bits << 1) | u128::from(p > small.get_pixel(x + 1, y)[0]);
            bits = (bits << 1) | u128::from(p > small.get_pixel(x, y + 1)[0]);
        }
    }
    bits
}
fn alpha_gray(image: &image::RgbaImage) -> image::GrayImage {
    image::GrayImage::from_fn(image.width(), image.height(), |x, y| {
        let [r, g, b, a] = image.get_pixel(x, y).0.map(u32::from);
        let luma = (2126 * r + 7152 * g + 722 * b + 5000) / 10000;
        image::Luma([((luma * a + 128 * (255 - a) + 127) / 255) as u8])
    })
}

#[derive(Clone, Copy)]
pub(super) struct Fingerprint {
    pub(super) hash: u128,
    pub(super) width: u32,
    pub(super) height: u32,
    pub(super) format: Format,
}

pub(super) fn fingerprint(file: &File, stamp: Stamp) -> Result<Fingerprint, Error> {
    let (format, pixels) = pixels(file, stamp)?;
    Ok(Fingerprint {
        hash: dhash(&pixels),
        width: pixels.width(),
        height: pixels.height(),
        format,
    })
}

#[test]
fn invisible_rgb_does_not_affect_hash() {
    let a = image::RgbaImage::from_fn(36, 32, |x, y| image::Rgba([x as u8, y as u8, 127, 0]));
    let b = image::RgbaImage::from_pixel(36, 32, image::Rgba([0, 255, 20, 0]));
    assert_eq!(dhash(&a.into()), dhash(&b.into()));
}
