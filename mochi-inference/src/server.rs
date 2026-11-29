//! A supervised `llama-server` sidecar (implementation plan §6.2).
//!
//! The server binds to 127.0.0.1 on a free port, requires a per-launch
//! bearer token, loads one model, and serves one request at a time. It is
//! killed when this handle drops. Its log goes to a file for diagnostics and
//! is used to confirm that a CUDA launch really offloaded to the GPU.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::Value;
use thiserror::Error;

use mochi_core::plugins::{QuestionSet, Scores};

use crate::analysis::{self, Analysis};
use crate::artifacts::Backend;
use crate::questions;

const MODEL_ALIAS: &str = "mochi-photo";
const CONTEXT_TOKENS: &str = "8192";

#[derive(Clone, Debug)]
pub struct LaunchConfig {
    pub server: PathBuf,
    pub model: PathBuf,
    pub projector: PathBuf,
    /// Cap on the vision tokens one image becomes.
    pub image_max_tokens: u32,
    pub backend: Backend,
    /// Receives the server's combined stdout and stderr.
    pub log_file: PathBuf,
    pub startup_timeout: Duration,
    pub request_timeout: Duration,
}

#[derive(Debug, Error)]
pub enum InferenceError {
    #[error("the AI runtime could not be started: {0}")]
    Start(String),
    #[error("the AI runtime stopped unexpectedly")]
    Crashed,
    #[error("the AI runtime did not respond in time")]
    TimedOut,
    #[error("the AI runtime returned an error ({0})")]
    Http(u16),
    #[error("the model returned an invalid result")]
    Malformed,
}

pub struct LlamaServer {
    child: Child,
    base_url: String,
    token: String,
    backend: Backend,
    client: reqwest::blocking::Client,
    log_file: PathBuf,
}

impl LlamaServer {
    /// Start the server and wait until it reports healthy. `contain` gets the
    /// child right after spawning, to tie its lifetime to the application
    /// (a Windows Job Object or a process group).
    pub fn start(config: &LaunchConfig, contain: &dyn Fn(&Child)) -> Result<Self, InferenceError> {
        let port = free_port().map_err(|error| InferenceError::Start(error.to_string()))?;
        let token = format!(
            "{}{}",
            uuid::Uuid::new_v4().simple(),
            uuid::Uuid::new_v4().simple()
        );
        let log = File::create(&config.log_file)
            .map_err(|error| InferenceError::Start(format!("log file: {error}")))?;
        let log_err = log
            .try_clone()
            .map_err(|error| InferenceError::Start(format!("log file: {error}")))?;
        let mut command = Command::new(&config.server);
        command
            .arg("--model")
            .arg(&config.model)
            .arg("--mmproj")
            .arg(&config.projector)
            .args(["--alias", MODEL_ALIAS, "--host", "127.0.0.1", "--port"])
            .arg(port.to_string())
            .args(["--ctx-size", CONTEXT_TOKENS, "--parallel", "1"])
            .arg("--image-max-tokens")
            .arg(config.image_max_tokens.to_string())
            .args(["--log-verbosity", "4"])
            .args([
                "--n-gpu-layers",
                if config.backend == Backend::Cpu {
                    "0"
                } else {
                    "99"
                },
            ])
            .env("LLAMA_API_KEY", &token)
            .stdin(Stdio::null())
            .stdout(log)
            .stderr(log_err);
        if config.backend == Backend::Cpu {
            command.arg("--no-mmproj-offload");
        }
        if let Some(directory) = config.server.parent() {
            // Runtime DLLs load from the server's own directory.
            command.current_dir(directory);
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            command.creation_flags(CREATE_NO_WINDOW);
        }
        let child = command
            .spawn()
            .map_err(|error| InferenceError::Start(error.to_string()))?;
        contain(&child);
        let client = reqwest::blocking::Client::builder()
            .timeout(config.request_timeout)
            .no_proxy()
            .build()
            .map_err(|error| InferenceError::Start(error.to_string()))?;
        let mut server = Self {
            child,
            base_url: format!("http://127.0.0.1:{port}"),
            token,
            backend: config.backend,
            client,
            log_file: config.log_file.clone(),
        };
        server.wait_ready(config.startup_timeout)?;
        if config.backend == Backend::Cuda && !server.offloaded_to_gpu() {
            return Err(InferenceError::Start(
                "the model did not load onto the GPU".to_owned(),
            ));
        }
        Ok(server)
    }

    #[must_use]
    pub const fn backend(&self) -> Backend {
        self.backend
    }

    /// Whether the process is still running.
    pub fn is_alive(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }

    fn wait_ready(&mut self, timeout: Duration) -> Result<(), InferenceError> {
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline {
            if !self.is_alive() {
                return Err(InferenceError::Start(
                    "the runtime exited during startup".to_owned(),
                ));
            }
            let healthy = self
                .client
                .get(format!("{}/health", self.base_url))
                .bearer_auth(&self.token)
                .timeout(Duration::from_secs(2))
                .send()
                .ok()
                .filter(|response| response.status().is_success())
                .and_then(|response| response.json::<Value>().ok())
                .is_some_and(|body| body["status"] == "ok");
            if healthy {
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(500));
        }
        Err(InferenceError::Start(
            "the runtime did not become ready in time".to_owned(),
        ))
    }

    /// Read the tail of the server log for GPU offload evidence.
    fn offloaded_to_gpu(&self) -> bool {
        let Ok(mut file) = File::open(&self.log_file) else {
            return false;
        };
        let length = file.metadata().map_or(0, |metadata| metadata.len());
        let _ = file.seek(SeekFrom::Start(length.saturating_sub(4 * 1024 * 1024)));
        let mut text = String::new();
        let _ = file.read_to_string(&mut text);
        offload_counts(&text).is_some_and(|(layers, total)| total > 0 && layers == total)
    }

    /// Analyze one JPEG preview; malformed output is retried once.
    pub fn analyze(&mut self, jpeg: &[u8]) -> Result<Analysis, InferenceError> {
        let body = analysis::request_body(jpeg, MODEL_ALIAS);
        for _ in 0..2 {
            let content = self.complete(&body)?;
            if let Ok(analysis) = analysis::normalize(&content) {
                return Ok(analysis);
            }
        }
        Err(InferenceError::Malformed)
    }

    /// Ask an analysis plugin's yes/no questions about one preview and read
    /// the probability of `true` for each; malformed output is retried once.
    pub fn ask(&mut self, image: &[u8], set: &QuestionSet) -> Result<Scores, InferenceError> {
        let body = questions::request_body(image, MODEL_ALIAS, set);
        for _ in 0..2 {
            let response = self.post(body.clone())?;
            if let Some(scores) = questions::probabilities(&response, set) {
                return Ok(scores);
            }
        }
        Err(InferenceError::Malformed)
    }

    fn complete(&mut self, body: &Value) -> Result<String, InferenceError> {
        let value = self.post(body.to_string())?;
        value["choices"][0]["message"]["content"]
            .as_str()
            .map(str::to_owned)
            .ok_or(InferenceError::Malformed)
    }

    fn post(&mut self, body: String) -> Result<Value, InferenceError> {
        let response = self
            .client
            .post(format!("{}/v1/chat/completions", self.base_url))
            .bearer_auth(&self.token)
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .body(body)
            .send()
            .map_err(|error| {
                if error.is_timeout() {
                    InferenceError::TimedOut
                } else if self.is_alive() {
                    InferenceError::Http(0)
                } else {
                    InferenceError::Crashed
                }
            })?;
        if !response.status().is_success() {
            return Err(InferenceError::Http(response.status().as_u16()));
        }
        response.json().map_err(|_| InferenceError::Malformed)
    }
}

impl Drop for LlamaServer {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn free_port() -> std::io::Result<u16> {
    Ok(TcpListener::bind(("127.0.0.1", 0))?.local_addr()?.port())
}

/// The last `offloaded N/M layers to GPU` line in a server log.
fn offload_counts(log: &str) -> Option<(u32, u32)> {
    log.lines().rev().find_map(|line| {
        let lower = line.to_ascii_lowercase();
        let rest = lower.split("offloaded ").nth(1)?;
        let (fraction, tail) = rest.split_once(' ')?;
        if !tail.starts_with("layers to gpu") {
            return None;
        }
        let (layers, total) = fraction.split_once('/')?;
        Some((layers.parse().ok()?, total.parse().ok()?))
    })
}

/// Path helper for callers that keep per-backend logs.
#[must_use]
pub fn log_path(directory: &Path, backend: Backend) -> PathBuf {
    directory.join(format!("llama-server-{}.log", backend.as_str()))
}

#[cfg(test)]
mod tests {
    use super::offload_counts;

    #[test]
    fn gpu_offload_is_read_from_the_last_log_line() {
        let log = "load_tensors: offloaded 10/65 layers to GPU\n\
                   noise\nload_tensors: offloaded 65/65 layers to GPU\nready";
        assert_eq!(offload_counts(log), Some((65, 65)));
        assert_eq!(
            offload_counts("offloaded 0/65 layers to GPU"),
            Some((0, 65))
        );
        assert_eq!(offload_counts("nothing here"), None);
    }
}
