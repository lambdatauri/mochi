# ADR 0034: Index TIFF exports in a Processed section

Status: accepted for implementation (owner request, 2026-11-20). Built and tested under Linux with generated TIFF fixtures; no owner TIFF corpus has been run yet. Amends plan §1, §3.1, §5.1, §7.3, and §10.

## Context

The MVP indexed proprietary RAW and DNG files only and deferred JPEG, HEIC, and TIFF (plan §1, §10). Owners also keep the developed results of their RAW files, usually 8- or 16-bit TIFF exports from Lightroom, Photoshop, or similar editors, next to or near the originals. They want to track those processed images in Mochi, separately from the RAW library, ordered by when the photo was taken.

LibRaw decodes camera RAW data, not ordinary RGB TIFF files. Many RAW formats (NEF, CR2, ARW, DNG) are themselves TIFF containers, so a file's kind cannot be told reliably from its bytes.

## Decision

- **Scope.** `.tif` and `.tiff` files (ASCII case-insensitive) are indexed as *processed* images. DNG stays a RAW format, decoded by LibRaw and shown in the Library, as before. JPEG and HEIC remain excluded.
- **Kind by extension.** `MediaKind` (`raw` or `processed`) comes from the file extension. `content_assets.media_kind` records the kind of the location that first registered the asset; identity is still BLAKE3 over the full file, so byte-identical copies remain one logical image. Each preview attempt decodes a copy according to that copy's own extension.
- **Decoding.** The isolated preview worker decodes processed images itself, never through LibRaw: the `image` crate's pure-Rust TIFF decoder under the same memory and edge limits as embedded JPEG previews, 8/16-bit and float samples reduced to 8-bit RGB, alpha dropped. EXIF is read with `kamadak-exif` (pure Rust) for camera, lens, exposure, and capture time (`DateTimeOriginal`, then `DateTimeDigitized`, then `DateTime`, as a camera-clock time like RAW capture times); EXIF orientation is applied. The preview request carries the kind (`PreviewRequest.kind`, absent meaning RAW), and the preview origin is recorded as `decoded`. Previews and thumbnails use the same sizes, WebP encoding, cache, and generator version as RAW previews.
- **Processed section.** A new **Processed** sidebar section lists processed images only; the Library lists RAW and DNG files only. Group views and **Show in Library** from a group or for orphans span both kinds. Facet counts follow the section. The dashboard reports `processedImages` as part of `uniqueImages`.
- **Ordering.** The Processed section is ordered by `content_assets.taken_at` descending, then id descending, with keyset pagination on `(taken_at, id)`. `taken_at` is the original's modification time when the asset is registered and is replaced by the EXIF capture time once the preview worker reads it. The Library keeps discovery order.
- **Analysis.** Processed images are analyzed like RAW images, from their previews, within the user's analysis scope (ADR 0005). Sequences are RAW-only, since an export is not a frame of a burst.
- **XMP.** No XMP is read from or written for processed images yet. Embedded metadata is never written into TIFF files (plan §1.2).

## Consequences

- Migration 0020 adds `media_kind` and `taken_at` (backfilled from the capture time, else the earliest location modification time), two indexes, and rebuilds `previews` to allow the `decoded` origin, keeping every row.
- An asset's position in the Processed section moves once its capture time is read. A keyset page loaded before that may skip or repeat that one image until the visible pages refresh, which they do on the next library change.
- Capture times are camera-clock times without a zone, while modification times are UTC, so images without EXIF can sort a few hours away from where they would by local time.
- Known gaps: embedded ICC profiles are ignored, so wide-gamut (ProPhoto, Adobe RGB) TIFFs look desaturated in previews and to the model; JPEG-compressed, CMYK, and some layered or unusual TIFF layouts may be reported as unsupported; images over the decode limits (20,000 px edge or 512 MB decoded) fail as too large; embedded XMP keywords in TIFFs are not imported; reading EXIF holds the whole file (up to 512 MB) in the worker's memory before decoding, since `kamadak-exif` parses TIFF containers in memory.
- Before claiming support: run an owner TIFF corpus (Lightroom and Photoshop exports, 8 and 16 bit, ProPhoto and sRGB, all eight orientations, LZW and ZIP compression, a multi-page file), and verify originals keep their hash.
