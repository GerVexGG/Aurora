use super::{files::Stamp, image_hash};
use crate::aurora_core::contracts::Error;
use base64::{Engine, engine::general_purpose::STANDARD};
use image::{DynamicImage, codecs::jpeg::JpegEncoder};
use serde::Deserialize;
use std::fs::File;

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Size {
    Thumbnail,
    Compare,
    Original,
}

pub(super) fn make(file: &File, stamp: Stamp, size: Size) -> Result<String, Error> {
    let (_, pixels) = image_hash::pixels(file, stamp)?;
    let pixels = match size {
        Size::Thumbnail => pixels.thumbnail(220, 220),
        Size::Compare => pixels.thumbnail(1280, 1280),
        Size::Original => {
            if u64::from(pixels.width()) * u64::from(pixels.height()) > 2_000_000 {
                return Err(image_hash::limit());
            }
            pixels
        }
    };
    let rgba = pixels.into_rgba8();
    let rgb = image::RgbImage::from_fn(rgba.width(), rgba.height(), |x, y| {
        let [red, green, blue, alpha] = rgba.get_pixel(x, y).0.map(u32::from);
        image::Rgb(
            [red, green, blue]
                .map(|channel| ((channel * alpha + 128 * (255 - alpha) + 127) / 255) as u8),
        )
    });
    let mut buffer = Vec::new();
    JpegEncoder::new_with_quality(&mut buffer, 82)
        .encode_image(&DynamicImage::ImageRgb8(rgb))
        .map_err(image_hash::decode_error)?;
    Ok(format!(
        "data:image/jpeg;base64,{}",
        STANDARD.encode(buffer)
    ))
}
