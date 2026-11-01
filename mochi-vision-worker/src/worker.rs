//! The request loop: read a preview, preprocess it, and embed it.

use std::fs::File;
use std::io::{self, BufRead, Read, Write};

use mochi_core::vision::{
    EmbedRequest, EmbedResponse, EmbedResult, VisionErrorKind, VisionFailure,
};
use mochi_platform::path_from_key;

use crate::model::{Embedder, LoadError};
use crate::preprocess;

/// Longest accepted request line; paths are hex-encoded.
const MAX_REQUEST_BYTES: u64 = 64 * 1024;
/// Previews are a few hundred kilobytes; anything far larger is not one.
const MAX_PREVIEW_BYTES: u64 = 64 * 1024 * 1024;

/// Serve requests from `input` until end of input. Each response is one line.
/// With `embedder` set to the load error, every request is answered with
/// [`VisionErrorKind::RuntimeUnavailable`], so the supervisor learns why
/// instead of seeing a worker that exits.
pub fn serve<R: BufRead, W: Write, E: Embedder>(
    input: &mut R,
    output: &mut W,
    embedder: &mut Result<E, LoadError>,
) -> io::Result<()> {
    loop {
        let mut line = Vec::new();
        let read = <&mut R as Read>::take(&mut *input, MAX_REQUEST_BYTES + 1)
            .read_until(b'\n', &mut line)?;
        if read == 0 {
            return Ok(());
        }
        let response = if u64::try_from(line.len()).unwrap_or(u64::MAX) > MAX_REQUEST_BYTES {
            // Drain the rest of the oversized line before answering.
            input.skip_until(b'\n')?;
            failed(0, VisionErrorKind::InvalidRequest, "request is too long")
        } else {
            match serde_json::from_slice::<EmbedRequest>(&line) {
                Ok(request) => handle(&request, embedder),
                Err(_) => failed(
                    0,
                    VisionErrorKind::InvalidRequest,
                    "request is not valid JSON",
                ),
            }
        };
        serde_json::to_writer(&mut *output, &response)?;
        output.write_all(b"\n")?;
        output.flush()?;
    }
}

fn handle<E: Embedder>(
    request: &EmbedRequest,
    embedder: &mut Result<E, LoadError>,
) -> EmbedResponse {
    let embedder = match embedder {
        Ok(embedder) => embedder,
        Err(error) => {
            return failed(
                request.id,
                VisionErrorKind::RuntimeUnavailable,
                &error.to_string(),
            );
        }
    };
    let Ok(path) = path_from_key(&request.preview) else {
        return failed(
            request.id,
            VisionErrorKind::InvalidRequest,
            "the preview path is invalid",
        );
    };
    let bytes = match read_bounded(&path) {
        Ok(bytes) => bytes,
        Err(kind) => return failed(request.id, kind, "the preview could not be read"),
    };
    let pixels = match preprocess::pixels(&bytes) {
        Ok(pixels) => pixels,
        Err(error) => {
            return failed(
                request.id,
                VisionErrorKind::UnreadableImage,
                &error.to_string(),
            );
        }
    };
    let result = match embedder.embed(pixels) {
        Ok(vector) => EmbedResult::Embedded(vector),
        Err(failure) => EmbedResult::Failed(failure),
    };
    EmbedResponse {
        id: request.id,
        result,
    }
}

fn read_bounded(path: &std::path::Path) -> Result<Vec<u8>, VisionErrorKind> {
    let file = File::open(path).map_err(|_| VisionErrorKind::Io)?;
    let mut bytes = Vec::new();
    file.take(MAX_PREVIEW_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| VisionErrorKind::Io)?;
    if u64::try_from(bytes.len()).unwrap_or(u64::MAX) > MAX_PREVIEW_BYTES {
        return Err(VisionErrorKind::UnreadableImage);
    }
    Ok(bytes)
}

fn failed(id: u64, kind: VisionErrorKind, message: &str) -> EmbedResponse {
    EmbedResponse {
        id,
        result: EmbedResult::Failed(VisionFailure {
            kind,
            message: message.to_owned(),
        }),
    }
}
