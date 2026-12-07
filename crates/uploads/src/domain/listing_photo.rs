use std::io::Cursor;

use image::{ImageReader, Rgba};
use jpeg_encoder::{ColorType, Encoder, SamplingFactor};

use super::{MirrorError, PictureRejected};

pub const LISTING_PHOTO_MAX_WIDTH: u32 = 1200;
const LISTING_PHOTO_JPEG_QUALITY: u8 = 80;

type Source = image::ImageBuffer<Rgba<u16>, Vec<u16>>;

fn decode(body: &[u8]) -> Option<Source> {
    let reader = ImageReader::new(Cursor::new(body))
        .with_guessed_format()
        .ok()?;
    Some(reader.decode().ok()?.into_rgba16())
}

pub fn compress_listing_photo(body: &[u8]) -> Result<Vec<u8>, MirrorError> {
    let source =
        decode(body).ok_or_else(|| PictureRejected::new("the photo could not be decoded"))?;
    let (width, height, pixels) = shrink_to_width(&source, LISTING_PHOTO_MAX_WIDTH);
    let encode_error = |error: String| anyhow::anyhow!("encode listing photo: {error}");
    let encoded_width = u16::try_from(width).map_err(|error| encode_error(error.to_string()))?;
    let encoded_height = u16::try_from(height).map_err(|error| encode_error(error.to_string()))?;
    let mut out = Vec::new();
    let mut encoder = Encoder::new(&mut out, LISTING_PHOTO_JPEG_QUALITY);
    encoder.set_sampling_factor(SamplingFactor::F_2_2);
    encoder
        .encode(&pixels, encoded_width, encoded_height, ColorType::Rgb)
        .map_err(|error| encode_error(error.to_string()))?;
    Ok(out)
}

fn shrink_to_width(source: &Source, max_width: u32) -> (u32, u32, Vec<u8>) {
    let (width, height) = source.dimensions();
    let (target_width, target_height) = if width <= max_width {
        (width, height)
    } else {
        let scaled = u64::from(height) * u64::from(max_width) / u64::from(width);
        (max_width, (scaled as u32).max(1))
    };
    let mut pixels = Vec::with_capacity(target_width as usize * target_height as usize * 3);
    let edge = |index: u32, size: u32, target: u32| {
        (u64::from(index) * u64::from(size) / u64::from(target)) as u32
    };
    for y in 0..target_height {
        let top = edge(y, height, target_height);
        let bottom = edge(y + 1, height, target_height).max(top + 1);
        for x in 0..target_width {
            let left = edge(x, width, target_width);
            let right = edge(x + 1, width, target_width).max(left + 1);
            pixels.extend_from_slice(&average_block(source, left, top, right, bottom));
        }
    }
    (target_width, target_height, pixels)
}

fn average_block(source: &Source, left: u32, top: u32, right: u32, bottom: u32) -> [u8; 3] {
    let mut sums = [0u64; 3];
    let mut count = 0u64;
    for y in top..bottom {
        for x in left..right {
            let Rgba([red, green, blue, alpha]) = *source.get_pixel(x, y);
            let alpha = u64::from(alpha);
            for (sum, channel) in sums.iter_mut().zip([red, green, blue]) {
                let premultiplied = u64::from(channel) * alpha / 0xffff;
                *sum += (premultiplied + (0xffff - alpha)) >> 8;
            }
            count += 1;
        }
    }
    sums.map(|sum| (sum / count) as u8)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid_jpeg(width: u16, height: u16) -> Vec<u8> {
        let pixels: Vec<u8> = (0..height)
            .flat_map(|y| (0..width).flat_map(move |x| [x as u8, y as u8, 90]))
            .collect();
        let mut out = Vec::new();
        Encoder::new(&mut out, 100)
            .encode(&pixels, width, height, ColorType::Rgb)
            .unwrap();
        out
    }

    #[test]
    fn wide_photos_shrink_to_the_max_width() {
        let original = solid_jpeg(3000, 2000);
        let compressed = compress_listing_photo(&original).unwrap();
        let decoded = decode(&compressed).unwrap();
        assert_eq!(decoded.dimensions(), (LISTING_PHOTO_MAX_WIDTH, 800));
        assert!(compressed.len() < original.len());
    }

    #[test]
    fn small_photos_keep_their_size() {
        let compressed = compress_listing_photo(&solid_jpeg(600, 400)).unwrap();
        assert_eq!(decode(&compressed).unwrap().dimensions(), (600, 400));
    }

    #[test]
    fn non_images_are_rejected() {
        assert!(matches!(
            compress_listing_photo(b"not an image"),
            Err(MirrorError::Rejected(_))
        ));
    }
}
