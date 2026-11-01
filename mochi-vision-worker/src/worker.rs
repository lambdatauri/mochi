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
    serve_loop(input, output, |id, bytes| {
        let result = process(bytes, embedder, |model, bytes| {
            let pixels = preprocess::pixels(bytes).map_err(unreadable)?;
            model.embed(pixels)
        });
        serde_json::to_value(EmbedResponse {
            id,
            result: match result {
                Ok(vector) => EmbedResult::Embedded(vector),
                Err(failure) => EmbedResult::Failed(failure),
            },
        })
        .map_err(io::Error::other)
    })
}

/// The same bounded protocol in animal mode.
pub fn serve_animals<R: BufRead, W: Write, D: crate::AnimalDetector>(
    input: &mut R,
    output: &mut W,
    detector: &mut Result<D, LoadError>,
) -> io::Result<()> {
    serve_loop(input, output, |id, bytes| {
        let result = process(bytes, detector, |model, bytes| {
            let image = preprocess::decode(bytes).map_err(unreadable)?;
            model.detect(&image)
        });
        serde_json::to_value(mochi_core::vision::DetectResponse {
            id,
            result: match result {
                Ok(animals) => mochi_core::vision::DetectResult::Detected(animals),
                Err(failure) => mochi_core::vision::DetectResult::Failed(failure),
            },
        })
        .map_err(io::Error::other)
    })
}

fn failure(kind: VisionErrorKind, message: &str) -> VisionFailure {
    VisionFailure {
        kind,
        message: message.to_owned(),
    }
}

fn unreadable(error: preprocess::PreprocessError) -> VisionFailure {
    failure(VisionErrorKind::UnreadableImage, &error.to_string())
}

fn process<M, T>(
    request: Result<EmbedRequest, VisionFailure>,
    model: &mut Result<M, LoadError>,
    run: impl FnOnce(&mut M, &[u8]) -> Result<T, VisionFailure>,
) -> Result<T, VisionFailure> {
    let request = request?;
    let model = model
        .as_mut()
        .map_err(|e| failure(VisionErrorKind::RuntimeUnavailable, &e.to_string()))?;
    let path = path_from_key(&request.preview).map_err(|_| {
        failure(
            VisionErrorKind::InvalidRequest,
            "the preview path is invalid",
        )
    })?;
    let bytes =
        read_bounded(&path).map_err(|kind| failure(kind, "the preview could not be read"))?;
    run(model, &bytes)
}

// EmbedRequest and DetectRequest have the same strict wire fields (id, preview).
// Parsing the common envelope once keeps framing and failures identical.
fn serve_loop<R: BufRead, W: Write>(
    input: &mut R,
    output: &mut W,
    mut respond: impl FnMut(u64, Result<EmbedRequest, VisionFailure>) -> io::Result<serde_json::Value>,
) -> io::Result<()> {
    loop {
        let mut line = Vec::new();
        let read = <&mut R as Read>::take(&mut *input, MAX_REQUEST_BYTES + 1)
            .read_until(b'\n', &mut line)?;
        if read == 0 {
            return Ok(());
        }
        let request = if line.len() as u64 > MAX_REQUEST_BYTES {
            if line.last() != Some(&b'\n') {
                input.skip_until(b'\n')?;
            }
            Err(failure(
                VisionErrorKind::InvalidRequest,
                "request is too long",
            ))
        } else {
            serde_json::from_slice::<EmbedRequest>(&line)
                .map_err(|_| failure(VisionErrorKind::InvalidRequest, "request is not valid JSON"))
        };
        let id = request.as_ref().map_or(0, |r| r.id);
        let response = respond(id, request)?;
        serde_json::to_writer(&mut *output, &response)?;
        output.write_all(b"\n")?;
        output.flush()?;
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::AnimalDetector;
    use mochi_core::vision::{AnimalDetection, DetectRequest, DetectResponse, DetectResult};
    use std::io::Cursor;

    struct Fake;
    impl AnimalDetector for Fake {
        fn detect(
            &mut self,
            image: &image::RgbImage,
        ) -> Result<Vec<AnimalDetection>, VisionFailure> {
            assert_eq!(image.dimensions(), (8, 6));
            Ok(vec![])
        }
    }

    fn run(input: &[u8], model: Result<Fake, LoadError>) -> Vec<DetectResponse> {
        let mut output = Vec::new();
        serve_animals(&mut Cursor::new(input), &mut output, &mut { model }).unwrap();
        String::from_utf8(output)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }

    fn request(path: &std::path::Path) -> Vec<u8> {
        let mut bytes = serde_json::to_vec(&DetectRequest {
            id: 7,
            preview: mochi_platform::path_key(path),
        })
        .unwrap();
        bytes.push(b'\n');
        bytes
    }

    #[test]
    fn valid_preview_and_unreadable_preview() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("preview.webp");
        image::RgbImage::new(8, 6).save(&path).unwrap();
        assert_eq!(
            run(&request(&path), Ok(Fake))[0].result,
            DetectResult::Detected(vec![])
        );
        std::fs::write(&path, b"invalid").unwrap();
        assert_failure(
            &run(&request(&path), Ok(Fake))[0],
            VisionErrorKind::UnreadableImage,
        );
        std::fs::remove_file(&path).unwrap();
        assert_failure(&run(&request(&path), Ok(Fake))[0], VisionErrorKind::Io);
    }

    fn assert_failure(response: &DetectResponse, kind: VisionErrorKind) {
        let DetectResult::Failed(failure) = &response.result else {
            panic!("expected failure");
        };
        assert_eq!(failure.kind, kind);
    }

    #[test]
    fn bad_lines_are_bounded_and_next_request_survives() {
        let valid = request(std::path::Path::new("/missing"));
        let mut input = b"not json
"
        .to_vec();
        input.extend(vec![b'x'; MAX_REQUEST_BYTES as usize + 100]);
        input.push(b'\n');
        input.extend(&valid);
        let responses = run(&input, Ok(Fake));
        assert_eq!(responses.len(), 3);
        assert_failure(&responses[0], VisionErrorKind::InvalidRequest);
        assert_failure(&responses[1], VisionErrorKind::InvalidRequest);
        assert_eq!(responses[2].id, 7);
        assert_failure(&responses[2], VisionErrorKind::Io);
        // A newline at the exact read boundary must not drain the next request.
        let mut input = vec![b'x'; MAX_REQUEST_BYTES as usize];
        input.push(b'\n');
        input.extend(valid);
        assert_eq!(run(&input, Ok(Fake)).len(), 2);
    }

    #[test]
    fn load_failure_precedes_preview_access() {
        let responses = run(
            &request(std::path::Path::new("/missing")),
            Err(LoadError::Detector),
        );
        assert_eq!(responses[0].id, 7);
        assert_failure(&responses[0], VisionErrorKind::RuntimeUnavailable);
    }
}
