//! Owns the one `llama-server` the application runs (plan §6.2): starts it
//! on first use, re-verifies runtime files before each launch, falls back
//! from CUDA to the separately installed CPU runtime once, and stops it after
//! an idle period so VRAM and memory are released.

use std::path::{Path, PathBuf};
use std::process::Child;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use mochi_core::plugins::{QuestionSet, Scores};

use crate::analysis::Analysis;
use crate::artifacts::{self, Backend, InstalledFile};
use crate::server::{self, InferenceError, LaunchConfig, LlamaServer};

/// A verified runtime installation for one backend.
#[derive(Clone, Debug)]
pub struct InstalledRuntime {
    pub backend: Backend,
    pub directory: PathBuf,
    pub files: Vec<InstalledFile>,
}

/// Everything needed to launch; supplied by the application from SQLite.
#[derive(Clone, Debug)]
pub struct InferenceSetup {
    pub model: PathBuf,
    pub projector: PathBuf,
    /// The `--image-max-tokens` cap for this model.
    pub image_max_tokens: u32,
    /// The user's preferred backend.
    pub preferred: Backend,
    pub runtimes: Vec<InstalledRuntime>,
    pub logs_dir: PathBuf,
}

impl InferenceSetup {
    fn runtime(&self, backend: Backend) -> Option<&InstalledRuntime> {
        self.runtimes
            .iter()
            .find(|runtime| runtime.backend == backend)
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub enum RuntimeStatus {
    #[default]
    Stopped,
    Starting(Backend),
    Ready(Backend),
    /// CUDA failed and CPU took over; the reason is shown in a banner.
    FellBack {
        reason: String,
    },
    Failed {
        reason: String,
    },
}

type Contain = Arc<dyn Fn(&Child) + Send + Sync>;

struct State {
    server: Option<LlamaServer>,
    status: RuntimeStatus,
    last_used: Instant,
    fallback_reason: Option<String>,
}

pub struct InferenceService {
    state: Mutex<State>,
    contain: Contain,
    startup_timeout: Duration,
    request_timeout: Duration,
}

impl InferenceService {
    #[must_use]
    pub fn new(contain: Contain) -> Self {
        Self {
            state: Mutex::new(State {
                server: None,
                status: RuntimeStatus::Stopped,
                last_used: Instant::now(),
                fallback_reason: None,
            }),
            contain,
            startup_timeout: Duration::from_secs(300),
            request_timeout: Duration::from_secs(600),
        }
    }

    #[must_use]
    pub fn status(&self) -> RuntimeStatus {
        self.lock().status.clone()
    }

    /// Analyze one JPEG preview, starting the runtime if needed. Returns the
    /// analysis and the backend that produced it. Calls are serialized: one
    /// image at a time.
    pub fn analyze(
        &self,
        setup: &InferenceSetup,
        jpeg: &[u8],
    ) -> Result<(Analysis, Backend), InferenceError> {
        self.run(setup, |server| server.analyze(jpeg))
    }

    /// Ask an analysis plugin's questions about one preview, starting the
    /// runtime if needed. Serialized with analyses on the same runtime.
    pub fn ask(
        &self,
        setup: &InferenceSetup,
        image: &[u8],
        set: &QuestionSet,
    ) -> Result<(Scores, Backend), InferenceError> {
        self.run(setup, |server| server.ask(image, set))
    }

    fn run<T>(
        &self,
        setup: &InferenceSetup,
        request: impl FnOnce(&mut LlamaServer) -> Result<T, InferenceError>,
    ) -> Result<(T, Backend), InferenceError> {
        let mut state = self.lock();
        if state
            .server
            .as_mut()
            .is_some_and(|server| !server.is_alive())
        {
            state.server = None;
        }
        if state.server.is_none() {
            self.start(&mut state, setup)?;
        }
        let server = state.server.as_mut().expect("server was just started");
        let backend = server.backend();
        let result = request(server);
        state.last_used = Instant::now();
        if matches!(result, Err(InferenceError::Crashed)) {
            state.server = None;
            state.status = RuntimeStatus::Failed {
                reason: "the AI runtime stopped unexpectedly".to_owned(),
            };
        }
        result.map(|value| (value, backend))
    }

    /// Stop the runtime after `idle` without work. Returns whether it stopped.
    pub fn stop_if_idle(&self, idle: Duration) -> bool {
        let mut state = self.lock();
        if state.server.is_some() && state.last_used.elapsed() >= idle {
            state.server = None;
            state.status = RuntimeStatus::Stopped;
            return true;
        }
        false
    }

    /// Stop now, for example after the model or backend setting changed.
    pub fn stop(&self) {
        let mut state = self.lock();
        state.server = None;
        state.status = RuntimeStatus::Stopped;
        state.fallback_reason = None;
    }

    fn start(&self, state: &mut State, setup: &InferenceSetup) -> Result<(), InferenceError> {
        let mut order = vec![setup.preferred];
        // A GPU profile always keeps the CPU runtime as its fallback.
        if setup.preferred != Backend::Cpu {
            order.push(Backend::Cpu);
        }
        let mut first_error = None;
        for backend in order {
            let Some(runtime) = setup.runtime(backend) else {
                first_error.get_or_insert_with(|| {
                    format!("the {} runtime is not installed", backend.as_str())
                });
                continue;
            };
            state.status = RuntimeStatus::Starting(backend);
            match self.launch(setup, runtime) {
                Ok(server) => {
                    state.server = Some(server);
                    state.last_used = Instant::now();
                    state.status = match (&first_error, backend == setup.preferred) {
                        (Some(reason), false) => {
                            state.fallback_reason = Some(reason.clone());
                            RuntimeStatus::FellBack {
                                reason: reason.clone(),
                            }
                        }
                        _ => RuntimeStatus::Ready(backend),
                    };
                    if let Some(reason) = &first_error {
                        tracing::warn!(reason, "using the CPU runtime as a fallback");
                    }
                    return Ok(());
                }
                Err(error) => {
                    tracing::warn!(backend = backend.as_str(), %error, "runtime start failed");
                    first_error.get_or_insert_with(|| error.to_string());
                }
            }
        }
        let reason = first_error.unwrap_or_else(|| "no runtime is installed".to_owned());
        state.status = RuntimeStatus::Failed {
            reason: reason.clone(),
        };
        Err(InferenceError::Start(reason))
    }

    fn launch(
        &self,
        setup: &InferenceSetup,
        runtime: &InstalledRuntime,
    ) -> Result<LlamaServer, InferenceError> {
        // Never run files that changed since they were verified.
        artifacts::verify_installed(&runtime.directory, &runtime.files, &AtomicBool::new(false))
            .map_err(|_| InferenceError::Start("runtime files failed verification".to_owned()))?;
        let config = LaunchConfig {
            server: runtime.directory.join(artifacts::server_file_name()),
            model: setup.model.clone(),
            projector: setup.projector.clone(),
            image_max_tokens: setup.image_max_tokens,
            backend: runtime.backend,
            log_file: server::log_path(&setup.logs_dir, runtime.backend),
            startup_timeout: self.startup_timeout,
            request_timeout: self.request_timeout,
        };
        let contain = Arc::clone(&self.contain);
        LlamaServer::start(&config, &move |child| contain(child))
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Runtime directory under the cache root for `artifact_id`.
#[must_use]
pub fn runtime_directory(cache_root: &Path, artifact_id: &str) -> PathBuf {
    cache_root.join("runtimes").join(artifact_id)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::time::Duration;

    use super::{InferenceService, InferenceSetup, RuntimeStatus};
    use crate::artifacts::Backend;
    use crate::server::InferenceError;

    #[test]
    fn missing_runtimes_fail_clearly_and_idle_stop_is_a_no_op() {
        let service = InferenceService::new(Arc::new(|_| {}));
        let setup = InferenceSetup {
            model: "model.gguf".into(),
            projector: "mmproj.gguf".into(),
            image_max_tokens: 512,
            preferred: Backend::Cuda,
            runtimes: Vec::new(),
            logs_dir: std::env::temp_dir(),
        };
        let error = service.analyze(&setup, b"jpeg").unwrap_err();
        assert!(matches!(error, InferenceError::Start(reason) if reason.contains("cuda")));
        assert!(matches!(service.status(), RuntimeStatus::Failed { .. }));
        assert!(!service.stop_if_idle(Duration::ZERO));
        service.stop();
        assert_eq!(service.status(), RuntimeStatus::Stopped);
    }
}
