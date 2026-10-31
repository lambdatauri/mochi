//! Scene-pack embeddings from a queued job to a stored vector (plan §6.7),
//! with a fake embedder standing in for the vision worker.

use std::fs;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use mochi_app::{
    IndexingConcurrency, ProjectionJobHandler, SCENE_MODEL, VisionEmbeddingJobHandler,
    indexing_runner, register_previews,
};
use mochi_cache::PreviewCache;
use mochi_core::preview::{
    EncodedImage, GeneratedPreview, GeneratorFailure, PREVIEW_GENERATOR_VERSION, PreviewGenerator,
    PreviewOrigin, PreviewRequest, PreviewResult, RawMetadata,
};
use mochi_core::vision::{
    EmbedRequest, EmbedResult, VISION_EMBEDDING_DIMS, VisionEmbedder, VisionErrorKind,
    VisionFailure, VisionWorkerFailure,
};
use mochi_core::{JobKind, JobState};
use mochi_db::{Database, DatabaseWriter, JobOrigin, ReadPool, ReadPoolOptions};
use mochi_jobs::{JobRunner, RunnerConfig, SystemClock, shutdown_channel};
use mochi_platform::path_from_key;
use sha2::{Digest, Sha256};

fn preview_webp() -> Vec<u8> {
    let image = image::RgbImage::from_fn(4, 3, |x, y| image::Rgb([x as u8 * 60, y as u8 * 80, 20]));
    let mut bytes = Vec::new();
    image
        .write_to(
            &mut std::io::Cursor::new(&mut bytes),
            image::ImageFormat::WebP,
        )
        .unwrap();
    bytes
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
                sha256: Sha256::digest(bytes)
                    .iter()
                    .map(|byte| format!("{byte:02x}"))
                    .collect(),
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

/// Answers with a fixed unit vector or a configured failure, and records
/// the preview files it was asked about.
struct FakeEmbedder {
    answer: Result<EmbedResult, VisionWorkerFailure>,
    seen: Mutex<Vec<Vec<u8>>>,
}

impl FakeEmbedder {
    fn answering(answer: Result<EmbedResult, VisionWorkerFailure>) -> Arc<Self> {
        Arc::new(Self {
            answer,
            seen: Mutex::new(Vec::new()),
        })
    }

    fn unit() -> EmbedResult {
        let mut vector = vec![0.0; VISION_EMBEDDING_DIMS];
        vector[1] = 1.0;
        EmbedResult::Embedded(vector)
    }
}

impl VisionEmbedder for FakeEmbedder {
    fn embed(&self, request: &EmbedRequest) -> Result<EmbedResult, VisionWorkerFailure> {
        let preview = fs::read(path_from_key(&request.preview).unwrap()).unwrap();
        self.seen.lock().unwrap().push(preview);
        self.answer.clone()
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

    fn only_asset(&self) -> uuid::Uuid {
        let pool = ReadPool::open(
            &self.directory.path().join("library.sqlite"),
            ReadPoolOptions::default(),
        )
        .unwrap();
        pool.get().unwrap().browse_assets(None, 10).unwrap().assets[0].asset_id
    }

    async fn queue(&self) -> u64 {
        self.writer
            .call(|db| db.queue_missing_embeddings(SCENE_MODEL, JobOrigin::Automatic))
            .await
            .unwrap()
            .unwrap()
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

    /// Run the queue with `embedder` until no embedding job is unfinished.
    async fn run(&self, embedder: Arc<FakeEmbedder>) {
        let mut runner =
            JobRunner::with_clock(self.writer.clone(), config(), Arc::new(SystemClock)).unwrap();
        runner
            .register(
                JobKind::VisionEmbedding,
                1,
                Arc::new(VisionEmbeddingJobHandler::new(
                    self.writer.clone(),
                    self.cache.clone(),
                    embedder,
                )),
            )
            .unwrap();
        runner
            .register(
                JobKind::SearchProjection,
                1,
                Arc::new(ProjectionJobHandler::new(self.writer.clone())),
            )
            .unwrap();
        let (shutdown, signal) = shutdown_channel();
        let running = tokio::spawn(runner.run(signal));
        self.wait_until(|db| db.count_unfinished_jobs().unwrap() == 0)
            .await;
        shutdown.shutdown();
        running.await.unwrap();
    }

    fn job_states(&self) -> Vec<JobState> {
        let pool = ReadPool::open(
            &self.directory.path().join("library.sqlite"),
            ReadPoolOptions::default(),
        )
        .unwrap();
        pool.get()
            .unwrap()
            .list_jobs(
                &[JobState::Completed, JobState::Failed, JobState::Queued],
                None,
                50,
            )
            .unwrap()
            .into_iter()
            .filter(|job| job.kind == JobKind::VisionEmbedding)
            .map(|job| job.state)
            .collect()
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn each_previewed_image_is_embedded_once_from_its_cached_preview() {
    let library = Library::indexed().await;
    let asset = library.only_asset();
    assert_eq!(library.queue().await, 1);
    let embedder = FakeEmbedder::answering(Ok(FakeEmbedder::unit()));
    library.run(embedder.clone()).await;

    // The worker was pointed at the verified cached preview itself.
    assert_eq!(*embedder.seen.lock().unwrap(), vec![preview_webp()]);
    let stored = library
        .writer
        .call(move |db| db.embedding(asset, SCENE_MODEL))
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(stored.len(), VISION_EMBEDDING_DIMS);
    assert_eq!(stored[1], 1.0);
    assert_eq!(library.job_states(), vec![JobState::Completed]);
    // Nothing is left to queue.
    assert_eq!(library.queue().await, 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_missing_runtime_fails_the_job_without_retrying_or_storing() {
    let library = Library::indexed().await;
    let asset = library.only_asset();
    library.queue().await;
    let embedder = FakeEmbedder::answering(Ok(EmbedResult::Failed(VisionFailure {
        kind: VisionErrorKind::RuntimeUnavailable,
        message: "ONNX Runtime could not be loaded".to_owned(),
    })));
    library.run(embedder.clone()).await;
    assert_eq!(embedder.seen.lock().unwrap().len(), 1);
    assert_eq!(library.job_states(), vec![JobState::Failed]);
    let stored = library
        .writer
        .call(move |db| db.has_embedding(asset, SCENE_MODEL))
        .await
        .unwrap()
        .unwrap();
    assert!(!stored);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_unusable_embedding_is_not_stored() {
    let library = Library::indexed().await;
    let asset = library.only_asset();
    library.queue().await;
    let embedder = FakeEmbedder::answering(Ok(EmbedResult::Embedded(vec![f32::NAN; 4])));
    library.run(embedder).await;
    assert_eq!(library.job_states(), vec![JobState::Failed]);
    let stored = library
        .writer
        .call(move |db| db.has_embedding(asset, SCENE_MODEL))
        .await
        .unwrap()
        .unwrap();
    assert!(!stored);
}

/// The prompt vector of "a photo of fireworks." as an image embedding.
fn looks_like_fireworks() -> Vec<f32> {
    let bytes = include_bytes!("../../mochi-core/src/scene/prompts-v1.f32");
    let row = mochi_core::scene::PROMPTS
        .iter()
        .position(|prompt| *prompt == "a photo of fireworks.")
        .unwrap();
    bytes[row * VISION_EMBEDDING_DIMS * 4..(row + 1) * VISION_EMBEDDING_DIMS * 4]
        .chunks_exact(4)
        .map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]]))
        .collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_switch_rebuilds_search_through_the_projection_job() {
    let library = Library::indexed().await;
    library.queue().await;
    library
        .run(FakeEmbedder::answering(Ok(EmbedResult::Embedded(
            looks_like_fireworks(),
        ))))
        .await;
    let found = |library: &Library| {
        let writer = library.writer.clone();
        async move {
            writer
                .call(|db| {
                    db.search_assets("fireworks", None, 10)
                        .map(|hits| hits.len())
                })
                .await
                .unwrap()
                .unwrap()
        }
    };
    // Stored while the pack is off: nothing to find yet.
    assert_eq!(found(&library).await, 0);

    for (enabled, expected) in [(true, 1), (false, 0)] {
        library
            .writer
            .call(move |db| db.set_scene_pack_enabled(enabled))
            .await
            .unwrap()
            .unwrap();
        // The switch only marks assets dirty; the queued job rebuilds them.
        library
            .run(FakeEmbedder::answering(Err(
                VisionWorkerFailure::Unavailable,
            )))
            .await;
        assert_eq!(found(&library).await, expected, "enabled: {enabled}");
    }
}
