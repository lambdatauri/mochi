//! AI analysis from a user request through the job runner to stored results,
//! with a fake analyzer standing in for `llama-server`.

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use mochi_app::analysis::{
    AiPaths, AnalysisJobHandler, Analyzer, BONSAI_PROFILE_ID, RuntimeMonitor, files_json,
};
use mochi_app::plugins::PluginJobHandler;
use mochi_app::{IndexingConcurrency, indexing_runner, register_previews};
use mochi_cache::PreviewCache;
use mochi_core::plugins::{QuestionSet, Scores};
use mochi_core::preview::{
    EncodedImage, GeneratedPreview, GeneratorFailure, PREVIEW_GENERATOR_VERSION, PreviewGenerator,
    PreviewOrigin, PreviewRequest, PreviewResult, RawMetadata,
};
use mochi_core::{JobKind, JobState};
use mochi_db::{
    Database, DatabaseWriter, JobOrigin, ModelProfileRecord, ReadPool, ReadPoolOptions,
    RuntimeRecord,
};
use mochi_inference::{
    Analysis, Backend, InferenceError, InferenceSetup, PROMPT_VERSION, RuntimeStatus,
};
use mochi_jobs::{JobRunner, RunnerConfig, SystemClock, shutdown_channel};
use mochi_platform::{path_from_key, path_key};
use sha2::{Digest, Sha256};

const MODEL_IDENTITY: &str = "test-model@1";
/// A tiny WebP preview, as the worker now writes, and its pixels.
fn preview_image() -> image::RgbImage {
    image::RgbImage::from_fn(4, 3, |x, y| image::Rgb([x as u8 * 60, y as u8 * 80, 20]))
}

fn preview_webp() -> Vec<u8> {
    let mut bytes = Vec::new();
    preview_image()
        .write_to(
            &mut std::io::Cursor::new(&mut bytes),
            image::ImageFormat::WebP,
        )
        .unwrap();
    bytes
}

fn hex_sha256(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

struct FakeGenerator;

impl PreviewGenerator for FakeGenerator {
    fn generate(&self, request: &PreviewRequest) -> Result<PreviewResult, GeneratorFailure> {
        let write = |key, bytes: &[u8]| {
            fs::write(path_from_key(key).unwrap(), bytes).unwrap();
            EncodedImage {
                width: 4,
                height: 3,
                byte_length: bytes.len() as u64,
                sha256: hex_sha256(bytes),
            }
        };
        Ok(PreviewResult::Generated(Box::new(GeneratedPreview {
            generator_version: PREVIEW_GENERATOR_VERSION.to_owned(),
            origin: PreviewOrigin::Embedded,
            preview: write(&request.preview_output, &preview_webp()),
            thumbnail: write(&request.thumbnail_output, b"thumb"),
            metadata: RawMetadata {
                raw_width: 4,
                raw_height: 3,
                ..RawMetadata::default()
            },
        })))
    }
}

/// Returns a fixed analysis, or fails with the configured error.
#[derive(Default)]
struct FakeAnalyzer {
    calls: AtomicUsize,
    inputs: Mutex<Vec<(Vec<u8>, Backend)>>,
    malformed: bool,
    /// Analyses see an aurora, so the aurora plugin's questions follow.
    aurora: bool,
    questions: AtomicUsize,
}

impl Analyzer for FakeAnalyzer {
    fn analyze(
        &self,
        setup: &InferenceSetup,
        jpeg: &[u8],
    ) -> Result<(Analysis, Backend), InferenceError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.inputs
            .lock()
            .unwrap()
            .push((jpeg.to_vec(), setup.preferred));
        if self.malformed {
            return Err(InferenceError::Malformed);
        }
        Ok((
            Analysis {
                description: "An oak at dusk.".to_owned(),
                tags: if self.aurora {
                    vec!["aurora borealis".to_owned(), "night sky".to_owned()]
                } else {
                    vec!["oak".to_owned(), "dusk".to_owned()]
                },
                categories: vec!["nature".to_owned()],
            },
            setup.preferred,
        ))
    }

    fn ask(
        &self,
        setup: &InferenceSetup,
        image: &[u8],
        set: &QuestionSet,
    ) -> Result<(Scores, Backend), InferenceError> {
        self.questions.fetch_add(1, Ordering::SeqCst);
        assert!(image.starts_with(b"\x89PNG\r\n\x1a\n"));
        assert_eq!(set.questions.len(), 10);
        let scores = [
            ("aurora", 0.95),
            ("green", 0.99),
            ("red", 0.2),
            ("purple", 0.9),
        ]
        .into_iter()
        .map(|(key, p)| (key.to_owned(), p))
        .collect();
        Ok((scores, setup.preferred))
    }

    fn status(&self) -> RuntimeStatus {
        RuntimeStatus::Ready(Backend::Cpu)
    }
}

fn config() -> RunnerConfig {
    RunnerConfig {
        lease_seconds: 60,
        heartbeat: Duration::from_millis(50),
        idle_poll: Duration::from_millis(20),
        recovery_interval: Duration::from_secs(1),
    }
}

struct Library {
    directory: tempfile::TempDir,
    writer: DatabaseWriter,
    cache: PreviewCache,
}

impl Library {
    /// One indexed image with a ready preview.
    async fn indexed() -> Self {
        let directory = tempfile::tempdir().unwrap();
        fs::create_dir(directory.path().join("photos")).unwrap();
        fs::write(directory.path().join("photos/oak.cr3"), b"raw bytes").unwrap();
        let database = Database::open(&directory.path().join("library.sqlite")).unwrap();
        let (writer, _thread) = DatabaseWriter::spawn(database).unwrap();
        let cache = PreviewCache::new(directory.path().join("cache"));
        let library = Self {
            directory,
            writer,
            cache,
        };
        let concurrency = IndexingConcurrency::default();
        let limiter = concurrency.work_limiter.clone();
        let (mut runner, sources) = indexing_runner(
            library.writer.clone(),
            config(),
            Arc::new(SystemClock),
            concurrency,
        )
        .unwrap();
        register_previews(
            &mut runner,
            library.writer.clone(),
            library.cache.clone(),
            Arc::new(FakeGenerator),
            limiter,
        )
        .unwrap();
        let (shutdown, signal) = shutdown_channel();
        let running = tokio::spawn(runner.run(signal));
        sources
            .add_source(&library.directory.path().join("photos"))
            .await
            .unwrap();
        library
            .wait_until(|db| db.count_unfinished_jobs().unwrap() == 0)
            .await;
        shutdown.shutdown();
        running.await.unwrap();
        library
    }

    fn paths(&self) -> AiPaths {
        AiPaths {
            cache_root: self.directory.path().join("cache"),
            logs_dir: self.directory.path().join("logs"),
            models_dir: self.directory.path().join("models"),
        }
    }

    fn model_file(&self, name: &str) -> PathBuf {
        let path = self.directory.path().join(name);
        fs::write(&path, b"model").unwrap();
        path
    }

    /// Record a verified model and CPU runtime, as setup would.
    async fn set_up_ai(&self) {
        let profile = ModelProfileRecord {
            id: BONSAI_PROFILE_ID.to_owned(),
            kind: "bonsai".to_owned(),
            model_identity: MODEL_IDENTITY.to_owned(),
            model_path_key: path_key(&self.model_file("model.gguf")).as_bytes().to_vec(),
            projector_path_key: path_key(&self.model_file("mmproj.gguf"))
                .as_bytes()
                .to_vec(),
            verified_at: String::new(),
        };
        let runtime = RuntimeRecord {
            backend: "cpu".to_owned(),
            artifact_id: "cpu-runtime".to_owned(),
            rel_dir: "runtimes/cpu-runtime".to_owned(),
            files_json: files_json(&[]),
            verified_at: String::new(),
        };
        self.writer
            .call(move |db| {
                db.record_model_profile(&profile)?;
                db.record_runtime(&runtime)
            })
            .await
            .unwrap()
            .unwrap();
    }

    async fn only_asset(&self) -> uuid::Uuid {
        let pool = ReadPool::open(
            &self.directory.path().join("library.sqlite"),
            ReadPoolOptions::default(),
        )
        .unwrap();
        pool.get().unwrap().browse_assets(None, 10).unwrap().assets[0].asset_id
    }

    async fn request(&self, asset: uuid::Uuid) {
        self.writer
            .call(move |db| {
                db.request_analysis(&[asset], MODEL_IDENTITY, PROMPT_VERSION, JobOrigin::User, 0)
            })
            .await
            .unwrap()
            .unwrap();
    }

    /// Wait until an analysis job has failed for good.
    async fn wait_for_failed_analysis(&self) {
        let pool = ReadPool::open(
            &self.directory.path().join("library.sqlite"),
            ReadPoolOptions::default(),
        )
        .unwrap();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
        loop {
            let failed = pool
                .get()
                .unwrap()
                .list_jobs(&[JobState::Failed], None, 10)
                .unwrap()
                .into_iter()
                .any(|job| job.kind == JobKind::AiAnalysis);
            if failed {
                return;
            }
            assert!(tokio::time::Instant::now() < deadline, "timed out");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    async fn wait_until(&self, done: impl Fn(&mut Database) -> bool + Send + Clone + 'static) {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
        loop {
            let check = done.clone();
            if self.writer.call(move |db| check(db)).await.unwrap() {
                return;
            }
            assert!(tokio::time::Instant::now() < deadline, "timed out");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    fn runner(&self, analyzer: Arc<FakeAnalyzer>) -> JobRunner<DatabaseWriter> {
        let mut runner =
            JobRunner::with_clock(self.writer.clone(), config(), Arc::new(SystemClock)).unwrap();
        runner
            .register(
                JobKind::AiAnalysis,
                1,
                Arc::new(AnalysisJobHandler::new(
                    self.writer.clone(),
                    self.cache.clone(),
                    self.paths(),
                    analyzer.clone(),
                    Arc::new(RuntimeMonitor::default()),
                )),
            )
            .unwrap();
        runner
            .register(
                JobKind::AiPlugin,
                1,
                Arc::new(PluginJobHandler::new(
                    self.writer.clone(),
                    self.cache.clone(),
                    self.paths(),
                    analyzer,
                    Arc::new(RuntimeMonitor::default()),
                )),
            )
            .unwrap();
        runner
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn requested_images_are_analyzed_once_from_their_preview() {
    let library = Library::indexed().await;
    library.set_up_ai().await;
    let asset = library.only_asset().await;
    library.request(asset).await;

    let analyzer = Arc::new(FakeAnalyzer::default());
    let runner = library.runner(analyzer.clone());
    let (shutdown, signal) = shutdown_channel();
    let running = tokio::spawn(runner.run(signal));
    library
        .wait_until(move |db| {
            db.has_analysis(asset, MODEL_IDENTITY, PROMPT_VERSION)
                .unwrap()
        })
        .await;
    shutdown.shutdown();
    running.await.unwrap();

    let inputs = analyzer.inputs.lock().unwrap().clone();
    assert_eq!(inputs.len(), 1);
    let (sent, backend) = &inputs[0];
    assert_eq!(*backend, Backend::Cpu);
    // The runtime cannot read WebP, so the model gets the same pixels as PNG.
    assert!(sent.starts_with(b"\x89PNG\r\n\x1a\n"));
    assert_eq!(
        image::load_from_memory(sent).unwrap().to_rgb8(),
        preview_image()
    );
    // A second request for the analyzed image queues nothing.
    let again = library
        .writer
        .call(move |db| {
            db.request_analysis(&[asset], MODEL_IDENTITY, PROMPT_VERSION, JobOrigin::User, 0)
        })
        .await
        .unwrap()
        .unwrap();
    assert_eq!((again.queued, again.already_analyzed), (0, 1));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_aurora_analysis_runs_the_aurora_plugin_and_tags_its_colours() {
    let library = Library::indexed().await;
    library.set_up_ai().await;
    let asset = library.only_asset().await;
    library.request(asset).await;

    let analyzer = Arc::new(FakeAnalyzer {
        aurora: true,
        ..FakeAnalyzer::default()
    });
    let runner = library.runner(analyzer.clone());
    let (shutdown, signal) = shutdown_channel();
    let running = tokio::spawn(runner.run(signal));
    library
        .wait_until(move |db| {
            db.has_plugin_result(asset, "aurora", MODEL_IDENTITY)
                .unwrap()
        })
        .await;
    shutdown.shutdown();
    running.await.unwrap();

    assert_eq!(analyzer.calls.load(Ordering::SeqCst), 1);
    assert_eq!(analyzer.questions.load(Ordering::SeqCst), 1);
    // Tags come from the plugin's cutoffs; purple is stored but never tagged.
    let found = library
        .writer
        .call(|db| {
            Ok::<_, mochi_db::DbError>((
                db.search_assets("green aurora", None, 10)?.len(),
                db.search_assets("red aurora", None, 10)?.len(),
                db.search_assets("purple", None, 10)?.len(),
            ))
        })
        .await
        .unwrap()
        .unwrap();
    assert_eq!(found, (1, 1, 0));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn paused_analysis_waits_and_resumes() {
    let library = Library::indexed().await;
    library.set_up_ai().await;
    let asset = library.only_asset().await;
    library.request(asset).await;

    let analyzer = Arc::new(FakeAnalyzer::default());
    let runner = library.runner(analyzer.clone());
    let control = runner.control();
    control.set_kind_paused(JobKind::AiAnalysis, true);
    let (shutdown, signal) = shutdown_channel();
    let running = tokio::spawn(runner.run(signal));
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(analyzer.calls.load(Ordering::SeqCst), 0, "paused");

    control.set_kind_paused(JobKind::AiAnalysis, false);
    library
        .wait_until(move |db| {
            db.has_analysis(asset, MODEL_IDENTITY, PROMPT_VERSION)
                .unwrap()
        })
        .await;
    shutdown.shutdown();
    running.await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn missing_setup_and_malformed_output_fail_without_storing_results() {
    let library = Library::indexed().await;
    let asset = library.only_asset().await;
    library.request(asset).await;
    let analyzer = Arc::new(FakeAnalyzer::default());
    let (shutdown, signal) = shutdown_channel();
    let running = tokio::spawn(library.runner(analyzer.clone()).run(signal));
    library.wait_for_failed_analysis().await;
    shutdown.shutdown();
    running.await.unwrap();
    assert_eq!(analyzer.calls.load(Ordering::SeqCst), 0, "no setup, no run");

    library.set_up_ai().await;
    library.request(asset).await;
    let malformed = Arc::new(FakeAnalyzer {
        malformed: true,
        ..FakeAnalyzer::default()
    });
    let (shutdown, signal) = shutdown_channel();
    let running = tokio::spawn(library.runner(malformed.clone()).run(signal));
    library.wait_for_failed_analysis().await;
    shutdown.shutdown();
    running.await.unwrap();
    assert_eq!(
        malformed.calls.load(Ordering::SeqCst),
        mochi_db::MAX_JOB_ATTEMPTS as usize,
        "malformed output is retried, then fails"
    );
    assert!(
        !library
            .writer
            .call(move |db| db.has_analysis(asset, MODEL_IDENTITY, PROMPT_VERSION))
            .await
            .unwrap()
            .unwrap()
    );
}
