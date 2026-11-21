//! Best-effort camera metadata from processed TIFF files.

use std::io::Read;

use chrono::NaiveDateTime;
use exif::{In, Reader, Tag, Value};
use mochi_core::preview::RawMetadata;

use crate::render::MAX_DECODE_BYTES;

pub(crate) fn tiff_metadata(source: impl Read) -> RawMetadata {
    // The EXIF parser takes the TIFF bytes in memory and follows offsets within
    // them. Bound that read independently of the TIFF's decoded dimensions.
    let mut bytes = Vec::new();
    if source
        .take(MAX_DECODE_BYTES)
        .read_to_end(&mut bytes)
        .is_err()
    {
        return RawMetadata::default();
    }
    let Ok(exif) = Reader::new().read_raw(bytes) else {
        return RawMetadata::default();
    };
    let value = |tag| exif.get_field(tag, In::PRIMARY).map(|field| &field.value);
    let text = |tag| {
        let Value::Ascii(values) = value(tag)? else {
            return None;
        };
        let text = String::from_utf8_lossy(values.first()?);
        let text = text.trim_end_matches(|c: char| c == '\0' || c.is_whitespace());
        (!text.is_empty()).then(|| text.to_owned())
    };
    let positive = |number: f32| (number.is_finite() && number > 0.0).then_some(number);
    let rational = |tag| {
        let Value::Rational(numbers) = value(tag)? else {
            return None;
        };
        positive(numbers.first()?.to_f64() as f32)
    };
    let captured_at = [Tag::DateTimeOriginal, Tag::DateTimeDigitized, Tag::DateTime]
        .into_iter()
        .find_map(|tag| {
            let text = text(tag)?;
            NaiveDateTime::parse_from_str(&text, "%Y:%m:%d %H:%M:%S")
                .ok()
                .map(|time| time.and_utc().timestamp())
        });
    RawMetadata {
        make: text(Tag::Make),
        model: text(Tag::Model),
        lens: text(Tag::LensModel),
        captured_at,
        iso: value(Tag::PhotographicSensitivity)
            .and_then(|value| value.get_uint(0))
            .and_then(|iso| positive(iso as f32)),
        shutter_seconds: rational(Tag::ExposureTime),
        aperture: rational(Tag::FNumber),
        focal_length_mm: rational(Tag::FocalLength),
        ..RawMetadata::default()
    }
}
