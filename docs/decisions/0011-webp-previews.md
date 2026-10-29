# ADR 0011: WebP previews and background conversion of JPEG previews

Status: accepted.

## Context

Previews (1536 px) and thumbnails (320 px) were 8-bit JPEG at quality 85. The owner asked for a smaller format, WebP, that stays compatible with existing libraries and converts the previews already cached. The `image` crate encodes only lossless WebP, which is larger than the JPEGs. `llama-server` loads images through `stb_image`, which cannot read WebP.

## Decision

- **Encoding.** The preview worker encodes lossy WebP at quality 80 through libwebp (`webp` 0.3 / `libwebp-sys`, built from source; MIT wrappers over BSD-3 libwebp). All native code stays in `mochi-preview-worker`. New cache files are `<hash>-<length>.webp` and `.thumb.webp`.
- **Generator version unchanged.** Bumping `PREVIEW_GENERATOR_VERSION` would hide every existing preview and regenerate it from the RAW, which is slow and impossible for offline images. The version still marks changes to the pixels; the format is known from the stored path's extension (`PreviewFormat`).
- **Conversion.** Migration 0011 rebuilds `jobs` (every row, rowid, column, and index kept) to allow the `preview_conversion` kind. At each start Mochi queues, in batches of 500, one conversion per ready JPEG preview, keyed by the JPEG's SHA-256 so a failed conversion is not retried at every start. A one-worker pool sends a transcode request to the preview worker, which decodes the cached JPEG and writes WebP with the same dimensions beside it as `.from-jpeg.webp`, a name regeneration never writes. The supervisor verifies and installs both files, swaps the record only if it still names the same JPEG, and then deletes the JPEG; on any failure the JPEG stays in use. Conversions pause with preview generation during a cache move and while a chosen cache folder is unavailable.
- **Model input.** Analysis decodes a WebP preview with the pure-Rust `image` decoder and sends lossless PNG; JPEG previews are sent unchanged. The request's media type follows the bytes.
- **Serving.** `mochi-preview://` sets `image/webp` or `image/jpeg` from the path. WebView2, WKWebView, and WebKitGTK all decode WebP.

## Consequences

- Converted previews are one extra lossy generation over the original JPEG; newly generated ones are encoded once from the RAW.
- The quality gate (ADR 0004) was measured with JPEG previews. Model input now comes from WebP at quality 80, so re-score a sample of gate images before relying on the result for a release.
- Measured on 300 randomly sampled files of the owner's existing cache (34,450 JPEG files, 3.3 GB), re-encoding with the shipped settings saved 59.6% on previews and 50.9% on thumbnails, so that cache would shrink to about 1.4 GB.
