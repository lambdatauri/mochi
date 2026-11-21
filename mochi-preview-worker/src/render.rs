//! Orientation, resizing, image decoding, and WebP encoding of previews.

use std::fs::OpenOptions;
use std::io::{BufRead, Cursor, Seek, Write};
use std::path::Path;

use image::imageops::FilterType;
use image::{
    DynamicImage, ImageDecoder, ImageError, ImageFormat, ImageReader, Limits, RgbImage,
    metadata::Orientation,
};
use sha2::{Digest, Sha256};
use thiserror::Error;

/// Decoded images larger than this are refused.
pub(crate) const MAX_DECODE_BYTES: u64 = 512 * 1024 * 1024;
const MAX_DECODE_EDGE: u32 = 20_000;

#[derive(Debug, Error)]
pub enum RenderError {
    #[error("the embedded preview is not a valid image")]
    InvalidImage,
    #[error("the embedded preview exceeds decoding limits")]
    TooLarge,
    #[error("the source is not a valid TIFF image")]
    InvalidTiff,
    #[error("the TIFF uses unsupported features")]
    UnsupportedTiff,
    #[error("the pixel layout is not supported")]
    UnsupportedLayout,
    #[error("could not encode the preview")]
    Encode,
    #[error("could not write an output file: {0}")]
    Write(#[source] std::io::Error),
}

/// Decode a JPEG stream under memory and dimension limits.
pub fn decode_jpeg(bytes: &[u8]) -> Result<RgbImage, RenderError> {
    let mut reader = ImageReader::with_format(Cursor::new(bytes), ImageFormat::Jpeg);
    reader.limits(decode_limits());
    match reader.decode() {
        Ok(image) => Ok(image.into_rgb8()),
        Err(image::ImageError::Limits(_)) => Err(RenderError::TooLarge),
        Err(_) => Err(RenderError::InvalidImage),
    }
}

fn decode_limits() -> Limits {
    let mut limits = Limits::default();
    limits.max_alloc = Some(MAX_DECODE_BYTES);
    limits.max_image_width = Some(MAX_DECODE_EDGE);
    limits.max_image_height = Some(MAX_DECODE_EDGE);
    limits
}

pub(crate) fn decode_tiff(
    reader: impl BufRead + Seek,
) -> Result<(RgbImage, (u32, u32)), RenderError> {
    let mut reader = ImageReader::with_format(reader, ImageFormat::Tiff);
    let mut limits = decode_limits();
    reader.limits(limits.clone());
    let mut decoder = reader.into_decoder().map_err(tiff_error)?;
    // Reserve the output buffer before decoding, as ImageReader::decode does.
    limits.reserve(decoder.total_bytes()).map_err(tiff_error)?;
    decoder.set_limits(limits).map_err(tiff_error)?;
    let orientation = decoder.orientation().unwrap_or(Orientation::NoTransforms);
    let dimensions = decoder.dimensions();
    let image = DynamicImage::from_decoder(decoder).map_err(tiff_error)?;
    Ok((orient_exif(image.into_rgb8(), orientation), dimensions))
}

fn tiff_error(error: ImageError) -> RenderError {
    match error {
        ImageError::Limits(_) => RenderError::TooLarge,
        ImageError::Unsupported(_) => RenderError::UnsupportedTiff,
        _ => RenderError::InvalidTiff,
    }
}

fn orient_exif(image: RgbImage, orientation: Orientation) -> RgbImage {
    let mut image = DynamicImage::ImageRgb8(image);
    image.apply_orientation(orientation);
    image.into_rgb8()
}

/// Convert interleaved gray or RGB samples of 8 or 16 bits to 8-bit RGB.
pub fn pixels_to_rgb(
    data: &[u8],
    width: u32,
    height: u32,
    colors: u8,
    bits: u8,
) -> Result<RgbImage, RenderError> {
    if width == 0 || height == 0 || width > MAX_DECODE_EDGE || height > MAX_DECODE_EDGE {
        return Err(RenderError::UnsupportedLayout);
    }
    let bytes_per_sample = match bits {
        8 => 1,
        16 => 2,
        _ => return Err(RenderError::UnsupportedLayout),
    };
    if colors != 1 && colors != 3 {
        return Err(RenderError::UnsupportedLayout);
    }
    let pixels = u64::from(width) * u64::from(height);
    let expected = pixels * u64::from(colors) * bytes_per_sample;
    if u64::try_from(data.len()).map_or(true, |length| length < expected) {
        return Err(RenderError::UnsupportedLayout);
    }
    let sample = |index: usize| -> u8 {
        if bytes_per_sample == 1 {
            data[index]
        } else {
            // LibRaw writes 16-bit samples in native byte order; keep the high byte.
            let pair = [data[index * 2], data[index * 2 + 1]];
            (u16::from_ne_bytes(pair) >> 8) as u8
        }
    };
    let mut output = Vec::with_capacity(usize::try_from(pixels * 3).unwrap_or(0));
    for pixel in 0..usize::try_from(pixels).map_err(|_| RenderError::TooLarge)? {
        if colors == 1 {
            let gray = sample(pixel);
            output.extend_from_slice(&[gray, gray, gray]);
        } else {
            output.extend_from_slice(&[
                sample(pixel * 3),
                sample(pixel * 3 + 1),
                sample(pixel * 3 + 2),
            ]);
        }
    }
    RgbImage::from_raw(width, height, output).ok_or(RenderError::UnsupportedLayout)
}

/// Apply a LibRaw/dcraw orientation code. Bit 4 transposes; then bit 2
/// flips rows and bit 1 flips columns of the source, exactly as dcraw's
/// `flip_index` maps output pixels to source pixels. So 3 rotates 180°, 5
/// rotates 90° counter-clockwise, and 6 rotates 90° clockwise.
#[must_use]
pub fn orient(source: &RgbImage, flip: i32) -> RgbImage {
    let flip = if (0..8).contains(&flip) { flip } else { 0 };
    if flip == 0 {
        return source.clone();
    }
    let (width, height) = source.dimensions();
    let transpose = flip & 4 != 0;
    let (out_width, out_height) = if transpose {
        (height, width)
    } else {
        (width, height)
    };
    RgbImage::from_fn(out_width, out_height, |column, row| {
        let (mut source_row, mut source_column) = if transpose {
            (column, row)
        } else {
            (row, column)
        };
        if flip & 2 != 0 {
            source_row = height - 1 - source_row;
        }
        if flip & 1 != 0 {
            source_column = width - 1 - source_column;
        }
        *source.get_pixel(source_column, source_row)
    })
}

#[must_use]
pub fn long_edge(image: &RgbImage) -> u32 {
    image.width().max(image.height())
}

/// Shrink so the long edge is at most `max_edge`; never upscale.
#[must_use]
pub fn fit(image: &RgbImage, max_edge: u32) -> RgbImage {
    let (width, height) = image.dimensions();
    let edge = width.max(height);
    if edge <= max_edge {
        return image.clone();
    }
    let scale = |value: u32| -> u32 {
        let scaled =
            (u64::from(value) * u64::from(max_edge) + u64::from(edge) / 2) / u64::from(edge);
        u32::try_from(scaled).unwrap_or(max_edge).max(1)
    };
    image::imageops::resize(image, scale(width), scale(height), FilterType::Lanczos3)
}

pub fn encode_jpeg(image: &RgbImage, quality: u8) -> Result<Vec<u8>, RenderError> {
    let mut output = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut output, quality)
        .encode_image(&DynamicImage::ImageRgb8(image.clone()))
        .map_err(|_| RenderError::Encode)?;
    Ok(output)
}

/// Lossy WebP at `quality` (0–100) through libwebp.
pub fn encode_webp(image: &RgbImage, quality: f32) -> Result<Vec<u8>, RenderError> {
    webp::Encoder::from_rgb(image.as_raw(), image.width(), image.height())
        .encode_simple(false, quality)
        .map(|encoded| encoded.to_vec())
        .map_err(|_| RenderError::Encode)
}

/// Create `path` (which must not exist), write `bytes`, and flush them to
/// disk. Returns the lowercase hex SHA-256 of what was written.
pub fn write_new(path: &Path, bytes: &[u8]) -> Result<String, RenderError> {
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(RenderError::Write)?;
    if let Err(error) = file.write_all(bytes).and_then(|()| file.sync_all()) {
        drop(file);
        // Only the file this call created is removed.
        let _ = std::fs::remove_file(path);
        return Err(RenderError::Write(error));
    }
    Ok(sha256_hex(bytes))
}

#[must_use]
pub fn sha256_hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    Sha256::digest(bytes)
        .iter()
        .fold(String::with_capacity(64), |mut hex, byte| {
            write!(hex, "{byte:02x}").expect("writing to String cannot fail");
            hex
        })
}

#[cfg(test)]
mod tests {
    use image::{Rgb, RgbImage};

    use super::{
        decode_jpeg, encode_jpeg, encode_webp, fit, orient, orient_exif, pixels_to_rgb, sha256_hex,
        write_new,
    };

    /// 3x2 image whose pixels encode their own coordinates.
    fn labeled() -> RgbImage {
        RgbImage::from_fn(3, 2, |x, y| Rgb([x as u8, y as u8, 0]))
    }

    fn at(image: &RgbImage, x: u32, y: u32) -> (u8, u8) {
        let pixel = image.get_pixel(x, y);
        (pixel[0], pixel[1])
    }

    #[test]
    fn orientation_codes_match_dcraw() {
        let source = labeled();
        assert_eq!(orient(&source, 0), source);

        let half_turn = orient(&source, 3);
        assert_eq!(half_turn.dimensions(), (3, 2));
        assert_eq!(at(&half_turn, 0, 0), (2, 1));

        // 90° clockwise: the source's bottom-left corner becomes top-left.
        let clockwise = orient(&source, 6);
        assert_eq!(clockwise.dimensions(), (2, 3));
        assert_eq!(at(&clockwise, 0, 0), (0, 1));
        assert_eq!(at(&clockwise, 1, 0), (0, 0));

        // 90° counter-clockwise: the source's top-right corner becomes top-left.
        let counter = orient(&source, 5);
        assert_eq!(counter.dimensions(), (2, 3));
        assert_eq!(at(&counter, 0, 0), (2, 0));
        assert_eq!(at(&counter, 0, 2), (0, 0));

        // Unknown codes leave the image unchanged.
        assert_eq!(orient(&source, 42), source);
    }

    #[test]
    fn all_exif_orientations_reorder_a_non_square_image() {
        use image::metadata::Orientation;

        let source = labeled();
        for (code, expected) in [
            (1, [0, 1, 2, 3, 4, 5]),
            (2, [2, 1, 0, 5, 4, 3]),
            (3, [5, 4, 3, 2, 1, 0]),
            (4, [3, 4, 5, 0, 1, 2]),
            (5, [0, 3, 1, 4, 2, 5]),
            (6, [3, 0, 4, 1, 5, 2]),
            (7, [5, 2, 4, 1, 3, 0]),
            (8, [2, 5, 1, 4, 0, 3]),
        ] {
            let image = orient_exif(source.clone(), Orientation::from_exif(code).unwrap());
            assert_eq!(image.dimensions(), if code <= 4 { (3, 2) } else { (2, 3) });
            let labels: Vec<_> = image
                .pixels()
                .map(|pixel| pixel[0] + 3 * pixel[1])
                .collect();
            assert_eq!(labels, expected, "orientation {code}");
        }
    }

    #[test]
    fn fit_shrinks_long_edge_without_upscaling() {
        let wide = RgbImage::new(3000, 2000);
        assert_eq!(fit(&wide, 1536).dimensions(), (1536, 1024));
        let tall = RgbImage::new(2000, 3000);
        assert_eq!(fit(&tall, 320).dimensions(), (213, 320));
        let small = RgbImage::new(800, 600);
        assert_eq!(fit(&small, 1536).dimensions(), (800, 600));
    }

    #[test]
    fn samples_convert_to_eight_bit_rgb() {
        let gray = pixels_to_rgb(&[10, 20], 2, 1, 1, 8).unwrap();
        assert_eq!(gray.get_pixel(1, 0).0, [20, 20, 20]);
        let deep = [0x1234_u16, 0xff00, 0x0100]
            .iter()
            .flat_map(|sample| sample.to_ne_bytes())
            .collect::<Vec<_>>();
        let rgb = pixels_to_rgb(&deep, 1, 1, 3, 16).unwrap();
        assert_eq!(rgb.get_pixel(0, 0).0, [0x12, 0xff, 0x01]);
        assert!(pixels_to_rgb(&[1, 2], 2, 2, 1, 8).is_err(), "short buffer");
        assert!(
            pixels_to_rgb(&[1; 16], 2, 2, 4, 8).is_err(),
            "four channels"
        );
        assert!(pixels_to_rgb(&[1; 16], 2, 2, 1, 12).is_err(), "12-bit");
    }

    #[test]
    fn webp_is_lossy_riff_webp_and_smaller_than_the_jpeg() {
        let image = RgbImage::from_fn(640, 480, |x, y| {
            Rgb([(x % 256) as u8, (y % 256) as u8, ((x * y) % 256) as u8])
        });
        let webp = encode_webp(&image, 80.0).unwrap();
        assert_eq!(&webp[..4], b"RIFF");
        assert_eq!(&webp[8..12], b"WEBP");
        assert_eq!(&webp[12..16], b"VP8 ", "lossy bitstream");
        assert!(webp.len() < encode_jpeg(&image, 85).unwrap().len());
    }

    #[test]
    fn jpeg_round_trip_and_invalid_input() {
        let image = RgbImage::from_pixel(64, 32, Rgb([200, 100, 50]));
        let bytes = encode_jpeg(&image, 85).unwrap();
        let decoded = decode_jpeg(&bytes).unwrap();
        assert_eq!(decoded.dimensions(), (64, 32));
        assert!(decode_jpeg(b"not a jpeg").is_err());
        assert!(decode_jpeg(&bytes[..bytes.len() / 2]).is_err());
    }

    #[test]
    fn outputs_are_created_once_and_hashed() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("preview.jpg");
        let digest = write_new(&path, b"abc").unwrap();
        assert_eq!(
            digest,
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(digest, sha256_hex(b"abc"));
        assert!(write_new(&path, b"other").is_err(), "must not overwrite");
        assert_eq!(std::fs::read(&path).unwrap(), b"abc");
    }
}
