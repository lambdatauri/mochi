//! Turn preview bytes into the model's input tensor
//! ([`VISION_PREPROCESS_VERSION`] 1).

use fast_image_resize::images::Image;
use fast_image_resize::{FilterType, PixelType, ResizeAlg, ResizeOptions, Resizer};
use image::{ImageReader, Limits};
use mochi_core::vision::{VISION_IMAGE_SIZE, VISION_PREPROCESS_VERSION};

/// Previews are at most 1536 pixels on the long edge; this bound only stops
/// a damaged or hostile file from allocating without limit.
const MAX_DECODED_EDGE: u32 = 8192;
const MAX_DECODE_BYTES: u64 = 512 * 1024 * 1024;

const _: () = assert!(VISION_PREPROCESS_VERSION == 1, "update the transform below");

#[derive(Debug, thiserror::Error)]
pub enum PreprocessError {
    #[error("the preview is not a readable image")]
    Unreadable,
}

/// Decode a WebP or JPEG preview and return planar RGB values in −1–1,
/// `3 × VISION_IMAGE_SIZE²` long, channel-major.
pub fn pixels(bytes: &[u8]) -> Result<Vec<f32>, PreprocessError> {
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_DECODED_EDGE);
    limits.max_image_height = Some(MAX_DECODED_EDGE);
    limits.max_alloc = Some(MAX_DECODE_BYTES);
    let mut reader = ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|_| PreprocessError::Unreadable)?;
    reader.limits(limits);
    let rgb = reader
        .decode()
        .map_err(|_| PreprocessError::Unreadable)?
        .into_rgb8();
    let (width, height) = rgb.dimensions();
    if width == 0 || height == 0 {
        return Err(PreprocessError::Unreadable);
    }
    let source = Image::from_vec_u8(width, height, rgb.into_raw(), PixelType::U8x3)
        .map_err(|_| PreprocessError::Unreadable)?;
    let mut square = Image::new(VISION_IMAGE_SIZE, VISION_IMAGE_SIZE, PixelType::U8x3);
    // Squash, not crop: open_clip resizes the whole image to the square input.
    // Catmull-Rom is PIL's bicubic filter, and the convolution scales its
    // support when shrinking, as PIL's antialiased resize does.
    let options = ResizeOptions::new().resize_alg(ResizeAlg::Convolution(FilterType::CatmullRom));
    Resizer::new()
        .resize(&source, &mut square, &options)
        .map_err(|_| PreprocessError::Unreadable)?;
    Ok(to_planar(square.buffer()))
}

/// Interleaved 8-bit RGB to channel-major values mapped from 0–255 to −1–1.
fn to_planar(interleaved: &[u8]) -> Vec<f32> {
    let plane = interleaved.len() / 3;
    let mut out = vec![0.0; interleaved.len()];
    for (index, pixel) in interleaved.chunks_exact(3).enumerate() {
        for (channel, &value) in pixel.iter().enumerate() {
            out[channel * plane + index] = f32::from(value) / 127.5 - 1.0;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use image::{ImageFormat, Rgb, RgbImage};
    use mochi_core::vision::VISION_IMAGE_SIZE;

    use super::{pixels, to_planar};

    fn encoded(image: &RgbImage, format: ImageFormat) -> Vec<u8> {
        let mut bytes = Cursor::new(Vec::new());
        image.write_to(&mut bytes, format).unwrap();
        bytes.into_inner()
    }

    #[test]
    fn values_are_planar_and_span_minus_one_to_one() {
        let planar = to_planar(&[255, 0, 128, 0, 255, 0]);
        assert_eq!(planar.len(), 6);
        // Red plane, then green, then blue; two pixels each.
        assert_eq!(&planar[0..2], &[1.0, -1.0]);
        assert_eq!(&planar[2..4], &[-1.0, 1.0]);
        assert!((planar[4] - (128.0 / 127.5 - 1.0)).abs() < 1e-6);
        assert_eq!(planar[5], -1.0);
    }

    #[test]
    fn any_shape_becomes_the_square_input() {
        let wide = RgbImage::from_pixel(900, 300, Rgb([10, 200, 30]));
        let values = pixels(&encoded(&wide, ImageFormat::Jpeg)).unwrap();
        let side = VISION_IMAGE_SIZE as usize;
        assert_eq!(values.len(), 3 * side * side);
        assert!(values.iter().all(|value| (-1.0..=1.0).contains(value)));
    }

    #[test]
    fn a_flat_colour_stays_flat() {
        let flat = RgbImage::from_pixel(640, 480, Rgb([255, 0, 0]));
        let values = pixels(&encoded(&flat, ImageFormat::WebP)).unwrap();
        let plane = values.len() / 3;
        assert!(values[..plane].iter().all(|v| (v - 1.0).abs() < 1e-6));
        assert!(values[plane..].iter().all(|v| (v + 1.0).abs() < 1e-6));
    }

    #[test]
    fn non_images_are_rejected() {
        assert!(pixels(b"not an image").is_err());
        assert!(pixels(&[]).is_err());
    }
}
