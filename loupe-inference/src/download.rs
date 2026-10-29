//! Download pinned artifacts from their publishers (plan §6.3).
//!
//! Only the user-approved pinned files are fetched. A download streams into
//! `<file>.part`, resumes an interrupted `.part` with an HTTP range request,
//! and is renamed to its final name only after its size and SHA-256 match
//! the pin. Nothing downloaded is run or loaded before that verification.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use reqwest::StatusCode;
use reqwest::header::RANGE;
use thiserror::Error;

use crate::artifacts::{self, ArtifactError, PinnedArtifact};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(30);
/// Keep-alive probes let a dead connection fail instead of hanging.
const KEEPALIVE: Duration = Duration::from_secs(30);
const CHUNK_BYTES: usize = 256 * 1024;

#[derive(Debug, Error)]
pub enum DownloadError {
    #[error("the download could not be written: {0}")]
    Io(#[from] io::Error),
    #[error("the server could not be reached")]
    Network,
    #[error("the server answered with status {0}")]
    Status(u16),
    #[error("the downloaded file does not match the expected file")]
    Mismatch,
    #[error("the download was cancelled")]
    Cancelled,
}

impl From<ArtifactError> for DownloadError {
    fn from(error: ArtifactError) -> Self {
        match error {
            ArtifactError::Io(error) => Self::Io(error),
            ArtifactError::Cancelled => Self::Cancelled,
            _ => Self::Mismatch,
        }
    }
}

/// What a download is doing, for progress reports.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Stage {
    Downloading,
    Verifying,
}

/// Downloads pinned artifacts over HTTPS.
pub struct Downloader {
    client: reqwest::blocking::Client,
}

impl Downloader {
    pub fn new(user_agent: &str) -> Result<Self, DownloadError> {
        let client = reqwest::blocking::Client::builder()
            .connect_timeout(CONNECT_TIMEOUT)
            // Multi-GB transfers have no overall limit.
            .timeout(None)
            .tcp_keepalive(KEEPALIVE)
            .https_only(!cfg!(test))
            .user_agent(user_agent.to_owned())
            .build()
            .map_err(|_| DownloadError::Network)?;
        Ok(Self { client })
    }

    /// Fetch `artifact` into `folder` and verify it, reporting cumulative
    /// bytes of the current stage. A verified file already there is kept.
    pub fn fetch(
        &self,
        artifact: &PinnedArtifact,
        folder: &Path,
        cancel: &AtomicBool,
        progress: &mut dyn FnMut(Stage, u64),
    ) -> Result<PathBuf, DownloadError> {
        self.fetch_from(artifact, artifact.url, folder, cancel, progress)
    }

    fn fetch_from(
        &self,
        artifact: &PinnedArtifact,
        url: &str,
        folder: &Path,
        cancel: &AtomicBool,
        progress: &mut dyn FnMut(Stage, u64),
    ) -> Result<PathBuf, DownloadError> {
        fs::create_dir_all(folder)?;
        let target = folder.join(artifact.file_name);
        let noop = &mut |_| {};
        if target.is_file() && artifacts::verify(&target, artifact, cancel, noop).is_ok() {
            progress(Stage::Downloading, artifact.byte_length);
            return Ok(target);
        }
        let partial = folder.join(format!("{}.part", artifact.file_name));
        self.transfer(artifact, url, &partial, cancel, progress)?;
        match artifacts::verify(&partial, artifact, cancel, &mut |done| {
            progress(Stage::Verifying, done);
        }) {
            Ok(()) => {}
            Err(ArtifactError::Cancelled) => return Err(DownloadError::Cancelled),
            Err(_) => {
                // A corrupt or substituted file is never kept or resumed.
                let _ = fs::remove_file(&partial);
                return Err(DownloadError::Mismatch);
            }
        }
        fs::rename(&partial, &target)?;
        Ok(target)
    }

    fn transfer(
        &self,
        artifact: &PinnedArtifact,
        url: &str,
        partial: &Path,
        cancel: &AtomicBool,
        progress: &mut dyn FnMut(Stage, u64),
    ) -> Result<(), DownloadError> {
        let mut have = fs::metadata(partial).map_or(0, |metadata| metadata.len());
        if have > artifact.byte_length {
            fs::remove_file(partial)?;
            have = 0;
        }
        if have == artifact.byte_length {
            return Ok(());
        }
        let mut request = self.client.get(url);
        if have > 0 {
            request = request.header(RANGE, format!("bytes={have}-"));
        }
        let mut response = request.send().map_err(|_| DownloadError::Network)?;
        let mut file = match response.status() {
            StatusCode::PARTIAL_CONTENT if have > 0 => {
                OpenOptions::new().append(true).open(partial)?
            }
            StatusCode::OK => {
                // The server ignored the range; start over.
                have = 0;
                File::create(partial)?
            }
            status => return Err(DownloadError::Status(status.as_u16())),
        };
        progress(Stage::Downloading, have);
        let mut buffer = vec![0_u8; CHUNK_BYTES];
        loop {
            if cancel.load(Ordering::Relaxed) {
                file.flush()?;
                return Err(DownloadError::Cancelled);
            }
            let read = response
                .read(&mut buffer)
                .map_err(|_| DownloadError::Network)?;
            if read == 0 {
                break;
            }
            have += read as u64;
            if have > artifact.byte_length {
                drop(file);
                let _ = fs::remove_file(partial);
                return Err(DownloadError::Mismatch);
            }
            file.write_all(&buffer[..read])?;
            progress(Stage::Downloading, have);
        }
        file.sync_all()?;
        if have == artifact.byte_length {
            Ok(())
        } else {
            // A short transfer keeps its `.part` so the next attempt resumes.
            Err(DownloadError::Network)
        }
    }
}

#[cfg(test)]
mod tests {
    use std::io::{BufRead, BufReader};
    use std::net::TcpListener;
    use std::sync::Arc;
    use std::sync::atomic::AtomicUsize;
    use std::thread;

    use super::*;
    use crate::artifacts::{ArtifactKind, sha256_file};

    /// Serve `body` over plain HTTP, honoring `Range: bytes=N-`, and count
    /// requests. `truncate` stops the first response early.
    fn serve(body: Vec<u8>, truncate: Option<usize>) -> (String, Arc<AtomicUsize>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let requests = Arc::new(AtomicUsize::new(0));
        let counter = requests.clone();
        thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { return };
                let count = counter.fetch_add(1, Ordering::SeqCst);
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut start = 0;
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                        break;
                    }
                    if let Some(range) = line.to_ascii_lowercase().strip_prefix("range: bytes=") {
                        start = range.trim().trim_end_matches('-').parse().unwrap();
                    }
                }
                let slice = &body[start..];
                let (status, sent) = match (count, truncate) {
                    (0, Some(cut)) => ("200 OK", &slice[..cut]),
                    _ if start > 0 => ("206 Partial Content", slice),
                    _ => ("200 OK", slice),
                };
                let header = format!(
                    "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    slice.len()
                );
                let _ = stream.write_all(header.as_bytes());
                let _ = stream.write_all(sent);
            }
        });
        (format!("http://{address}/file"), requests)
    }

    fn pinned(body: &[u8], directory: &Path) -> PinnedArtifact {
        let source = directory.join("source");
        fs::write(&source, body).unwrap();
        let digest = sha256_file(&source, &AtomicBool::new(false), &mut |_| {}).unwrap();
        PinnedArtifact {
            id: "test",
            kind: ArtifactKind::Model,
            backend: None,
            target: None,
            system_libraries: &[],
            file_name: "model.gguf",
            byte_length: body.len() as u64,
            sha256: Box::leak(digest.into_boxed_str()),
            description: "test model",
            url: "unused",
        }
    }

    fn body() -> Vec<u8> {
        (0..600_000_u32).map(|n| (n % 251) as u8).collect()
    }

    #[test]
    fn downloads_verify_and_are_kept_once_verified() {
        let directory = tempfile::tempdir().unwrap();
        let body = body();
        let artifact = pinned(&body, directory.path());
        let (url, requests) = serve(body.clone(), None);
        let downloader = Downloader::new("test").unwrap();
        let folder = directory.path().join("models");
        let cancel = AtomicBool::new(false);
        let mut last = 0;
        let path = downloader
            .fetch_from(&artifact, &url, &folder, &cancel, &mut |_, done| {
                last = done
            })
            .unwrap();
        assert_eq!(fs::read(&path).unwrap(), body);
        assert_eq!(last, body.len() as u64);
        assert!(!folder.join("model.gguf.part").exists());

        downloader
            .fetch_from(&artifact, &url, &folder, &cancel, &mut |_, _| {})
            .unwrap();
        assert_eq!(
            requests.load(Ordering::SeqCst),
            1,
            "a verified file is not fetched again"
        );
    }

    #[test]
    fn an_interrupted_download_resumes_where_it_stopped() {
        let directory = tempfile::tempdir().unwrap();
        let body = body();
        let artifact = pinned(&body, directory.path());
        let (url, requests) = serve(body.clone(), Some(200_000));
        let downloader = Downloader::new("test").unwrap();
        let folder = directory.path().join("models");
        let cancel = AtomicBool::new(false);
        assert!(
            downloader
                .fetch_from(&artifact, &url, &folder, &cancel, &mut |_, _| {})
                .is_err()
        );
        assert_eq!(
            fs::metadata(folder.join("model.gguf.part")).unwrap().len(),
            200_000
        );
        let path = downloader
            .fetch_from(&artifact, &url, &folder, &cancel, &mut |_, _| {})
            .unwrap();
        assert_eq!(fs::read(path).unwrap(), body);
        assert_eq!(requests.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn a_file_that_does_not_match_its_pin_is_discarded() {
        let directory = tempfile::tempdir().unwrap();
        let artifact = pinned(&body(), directory.path());
        let mut tampered = body();
        tampered[10] ^= 1;
        let (url, _) = serve(tampered, None);
        let folder = directory.path().join("models");
        let result = Downloader::new("test").unwrap().fetch_from(
            &artifact,
            &url,
            &folder,
            &AtomicBool::new(false),
            &mut |_, _| {},
        );
        assert!(matches!(result, Err(DownloadError::Mismatch)));
        assert!(!folder.join("model.gguf").exists());
        assert!(!folder.join("model.gguf.part").exists());
    }

    #[test]
    fn cancelling_stops_before_anything_is_verified() {
        let directory = tempfile::tempdir().unwrap();
        let body = body();
        let artifact = pinned(&body, directory.path());
        let (url, _) = serve(body, None);
        let result = Downloader::new("test").unwrap().fetch_from(
            &artifact,
            &url,
            &directory.path().join("models"),
            &AtomicBool::new(true),
            &mut |_, _| {},
        );
        assert!(matches!(result, Err(DownloadError::Cancelled)));
    }

    /// Fetches the real 19 MB CPU runtime; run with `--ignored` when online.
    #[test]
    #[ignore = "downloads from GitHub"]
    fn the_pinned_cpu_runtime_downloads_and_verifies() {
        let artifact = crate::artifacts::pinned("prism-b10735-win-cpu-x64").unwrap();
        let directory = tempfile::tempdir().unwrap();
        let path = Downloader::new("Loupe-test")
            .unwrap()
            .fetch(
                artifact,
                directory.path(),
                &AtomicBool::new(false),
                &mut |_, _| {},
            )
            .unwrap();
        assert_eq!(fs::metadata(path).unwrap().len(), artifact.byte_length);
    }

    #[test]
    fn every_pinned_artifact_has_an_https_source() {
        for artifact in crate::CATALOG {
            assert!(artifact.url.starts_with("https://"), "{}", artifact.id);
            assert!(
                artifact.url.ends_with(artifact.file_name),
                "{}",
                artifact.id
            );
        }
    }
}
