//! Preview generation from hashing through the cache, with fake and real workers.

use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use mochi_app::{
    IndexingConcurrency, ProcessPreviewGenerator, WorkerCommand, indexing_runner, register_previews,
};
use mochi_cache::PreviewCache;
use mochi_core::JobKind;
use mochi_core::preview::{
    EncodedImage, GeneratedPreview, GeneratorFailure, PREVIEW_GENERATOR_VERSION, PreviewErrorKind,
    PreviewFailure, PreviewGenerator, PreviewOrigin, PreviewRequest, PreviewResult, RawMetadata,
    TranscodeRequest, TranscodedPreview,
};
use mochi_db::{
    Database, DatabaseWriter, PreviewRecord, ReadPool, ReadPoolOptions, StoredPreviewImage,
};
use mochi_jobs::{RunnerConfig, SystemClock, shutdown_channel};
use mochi_platform::path_from_key;
use sha2::{Digest, Sha256};

fn hex_sha256(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// Writes fixed bytes as the preview and thumbnail, or fails as configured.
struct FakeGenerator {
    calls: AtomicUsize,
    transcodes: AtomicUsize,
    failure: Option<PreviewErrorKind>,
}

fn write_output(key: &mochi_core::PathKey, bytes: &[u8]) -> EncodedImage {
    fs::write(path_from_key(key).unwrap(), bytes).unwrap();
    EncodedImage {
        width: 4,
        height: 3,
        byte_length: bytes.len() as u64,
        sha256: hex_sha256(bytes),
    }
}

impl FakeGenerator {
    fn new(failure: Option<PreviewErrorKind>) -> Arc<Self> {
        Arc::new(Self {
            calls: AtomicUsize::new(0),
            transcodes: AtomicUsize::new(0),
            failure,
        })
    }
}

impl PreviewGenerator for FakeGenerator {
    fn generate(&self, request: &PreviewRequest) -> Result<PreviewResult, GeneratorFailure> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        if let Some(kind) = self.failure {
            return Ok(PreviewResult::Failed(PreviewFailure {
                kind,
                message: "fake failure".to_owned(),
            }));
        }
        let write = |key, bytes: &[u8]| {
            fs::write(path_from_key(key).unwrap(), bytes).unwrap();
            EncodedImage {
                width: 4,
                height: 3,
                byte_length: bytes.len() as u64,
                sha256: hex_sha256(bytes),
            }
        };
        let preview = write(&request.preview_output, b"preview bytes");
        let thumbnail = write(&request.thumbnail_output, b"thumb");
        Ok(PreviewResult::Generated(Box::new(GeneratedPreview {
            generator_version: PREVIEW_GENERATOR_VERSION.to_owned(),
            origin: PreviewOrigin::Embedded,
            preview,
            thumbnail,
            metadata: RawMetadata {
                make: Some("FakeCam".to_owned()),
                raw_width: 4,
                raw_height: 3,
                ..RawMetadata::default()
            },
        })))
    }

    fn transcode(&self, request: &TranscodeRequest) -> Result<PreviewResult, GeneratorFailure> {
        self.transcodes.fetch_add(1, Ordering::SeqCst);
        assert!(path_from_key(&request.preview_input).unwrap().is_file());
        if let Some(kind) = self.failure {
            return Ok(PreviewResult::Failed(PreviewFailure {
                kind,
                message: "fake failure".to_owned(),
            }));
        }
        Ok(PreviewResult::Transcoded(TranscodedPreview {
            preview: write_output(&request.preview_output, b"webp preview"),
            thumbnail: write_output(&request.thumbnail_output, b"webp thumb"),
        }))
    }
}

struct Library {
    directory: tempfile::TempDir,
    writer: DatabaseWriter,
    cache: PreviewCache,
}

impl Library {
    fn new() -> Self {
        let directory = tempfile::tempdir().unwrap();
        fs::create_dir(directory.path().join("photos")).unwrap();
        let database = Database::open(&directory.path().join("library.sqlite")).unwrap();
        let (writer, _thread) = DatabaseWriter::spawn(database).unwrap();
        let cache = PreviewCache::new(directory.path().join("cache"));
        Self {
            directory,
            writer,
            cache,
        }
    }

    fn root(&self) -> PathBuf {
        self.directory.path().join("photos")
    }

    /// Index the library with `generator` until every job is finished.
    async fn index(&self, generator: Arc<dyn PreviewGenerator>) {
        let config = RunnerConfig {
            lease_seconds: 60,
            heartbeat: Duration::from_millis(50),
            idle_poll: Duration::from_millis(20),
            recovery_interval: Duration::from_secs(1),
        };
        let concurrency = IndexingConcurrency::default();
        let limiter = concurrency.work_limiter.clone();
        let (mut runner, sources) = indexing_runner(
            self.writer.clone(),
            config,
            Arc::new(SystemClock),
            concurrency,
        )
        .unwrap();
        register_previews(
            &mut runner,
            self.writer.clone(),
            self.cache.clone(),
            generator,
            limiter,
        )
        .unwrap();
        let (shutdown, signal) = shutdown_channel();
        let running = tokio::spawn(runner.run(signal));
        sources.add_source(&self.root()).await.unwrap();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
        loop {
            let pending = self
                .writer
                .call(|db| db.count_unfinished_jobs())
                .await
                .unwrap()
                .unwrap();
            if pending == 0 {
                break;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "{pending} jobs stuck"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        shutdown.shutdown();
        running.await.unwrap();
    }

    async fn only_asset(&self) -> uuid::Uuid {
        let pool = ReadPool::open(
            &self.directory.path().join("library.sqlite"),
            ReadPoolOptions::default(),
        )
        .unwrap();
        let page = pool.get().unwrap().browse_assets(None, 10).unwrap();
        assert_eq!(page.assets.len(), 1);
        page.assets[0].asset_id
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn duplicates_get_one_verified_preview_in_the_cache() {
    let library = Library::new();
    fs::write(library.root().join("a.cr3"), b"same bytes").unwrap();
    fs::write(library.root().join("copy.cr3"), b"same bytes").unwrap();
    let generator = FakeGenerator::new(None);
    library.index(generator.clone()).await;
    assert_eq!(
        generator.calls.load(Ordering::SeqCst),
        1,
        "one preview per image"
    );

    let asset = library.only_asset().await;
    let record = library
        .writer
        .call(move |db| db.preview(asset))
        .await
        .unwrap()
        .unwrap();
    let Some(PreviewRecord::Ready {
        preview, thumbnail, ..
    }) = record
    else {
        panic!("expected a ready preview, got {record:?}");
    };
    assert!(library.cache.verify(&preview.path, &preview.image));
    assert!(library.cache.verify(&thumbnail.path, &thumbnail.image));
    assert_eq!(
        fs::read(library.cache.resolve(&preview.path)).unwrap(),
        b"preview bytes"
    );
    let metadata = library
        .writer
        .call(move |db| db.raw_metadata(asset))
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(metadata.make.as_deref(), Some("FakeCam"));
    // Temporary outputs were moved, not copied.
    assert_eq!(library.cache.sweep_temporary().unwrap(), 0);

    // Rescanning an unchanged library generates nothing new.
    library.index(generator.clone()).await;
    assert_eq!(generator.calls.load(Ordering::SeqCst), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn unsupported_files_are_recorded_once_and_not_retried() {
    let library = Library::new();
    fs::write(library.root().join("a.nef"), b"not a raw").unwrap();
    let generator = FakeGenerator::new(Some(PreviewErrorKind::Unsupported));
    library.index(generator.clone()).await;
    library.index(generator.clone()).await;
    assert_eq!(generator.calls.load(Ordering::SeqCst), 1);
    let asset = library.only_asset().await;
    let record = library
        .writer
        .call(move |db| db.preview(asset))
        .await
        .unwrap()
        .unwrap();
    assert!(matches!(
        record,
        Some(PreviewRecord::Failed(PreviewFailure {
            kind: PreviewErrorKind::Unsupported,
            ..
        }))
    ));
}

impl Library {
    /// Replace the asset's preview with a JPEG one, as made before ADR 0011.
    async fn make_legacy_jpeg(
        &self,
        asset: uuid::Uuid,
    ) -> (StoredPreviewImage, StoredPreviewImage) {
        let stored = |name: &str, bytes: &[u8]| {
            let path =
                mochi_core::CacheRelativePath::parse(&format!("previews/v/ab/{name}")).unwrap();
            let file = self.cache.resolve(&path);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(&file, bytes).unwrap();
            StoredPreviewImage {
                path,
                image: EncodedImage {
                    width: 4,
                    height: 3,
                    byte_length: bytes.len() as u64,
                    sha256: hex_sha256(bytes),
                },
            }
        };
        let preview = stored("a.jpg", b"jpeg preview");
        let thumbnail = stored("a.thumb.jpg", b"jpeg thumb");
        let (p, t) = (preview.clone(), thumbnail.clone());
        self.writer
            .call(move |db| {
                db.record_preview(
                    asset,
                    PreviewOrigin::Embedded,
                    &p,
                    &t,
                    &RawMetadata::default(),
                )?;
                db.enqueue_preview_conversions(500, 0)
            })
            .await
            .unwrap()
            .unwrap();
        (preview, thumbnail)
    }

    async fn ready_preview(&self, asset: uuid::Uuid) -> (StoredPreviewImage, StoredPreviewImage) {
        let record = self
            .writer
            .call(move |db| db.preview(asset))
            .await
            .unwrap()
            .unwrap();
        let Some(PreviewRecord::Ready {
            preview, thumbnail, ..
        }) = record
        else {
            panic!("expected a ready preview, got {record:?}");
        };
        (preview, thumbnail)
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn older_jpeg_previews_are_converted_to_webp_and_then_removed() {
    let library = Library::new();
    fs::write(library.root().join("a.cr3"), b"raw bytes").unwrap();
    let generator = FakeGenerator::new(None);
    library.index(generator.clone()).await;
    let asset = library.only_asset().await;
    let (fresh, _) = library.ready_preview(asset).await;
    assert!(
        fresh.path.as_str().ends_with(".webp"),
        "new previews are WebP"
    );

    let (jpeg, jpeg_thumbnail) = library.make_legacy_jpeg(asset).await;
    library.index(generator.clone()).await;
    assert_eq!(generator.transcodes.load(Ordering::SeqCst), 1);
    let (preview, thumbnail) = library.ready_preview(asset).await;
    assert!(preview.path.as_str().ends_with(".from-jpeg.webp"));
    assert!(thumbnail.path.as_str().ends_with(".thumb.from-jpeg.webp"));
    assert!(library.cache.verify(&preview.path, &preview.image));
    assert!(library.cache.verify(&thumbnail.path, &thumbnail.image));
    assert!(
        !library.cache.resolve(&jpeg.path).exists(),
        "the JPEG is removed"
    );
    assert!(!library.cache.resolve(&jpeg_thumbnail.path).exists());
    let pending = library
        .writer
        .call(|db| db.pending_preview_conversions())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(pending, 0);

    // A later start queues nothing more.
    let queued = library
        .writer
        .call(|db| db.enqueue_preview_conversions(500, 0))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(queued, 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_jpeg_that_cannot_be_converted_keeps_working() {
    let library = Library::new();
    fs::write(library.root().join("a.cr3"), b"raw bytes").unwrap();
    library.index(FakeGenerator::new(None)).await;
    let asset = library.only_asset().await;
    let (jpeg, _) = library.make_legacy_jpeg(asset).await;
    let broken = FakeGenerator::new(Some(PreviewErrorKind::Corrupt));
    library.index(broken.clone()).await;
    assert_eq!(broken.transcodes.load(Ordering::SeqCst), 1, "not retried");
    let (preview, _) = library.ready_preview(asset).await;
    assert_eq!(preview.path, jpeg.path);
    assert!(library.cache.verify(&preview.path, &preview.image));
}

/// The worker built alongside these tests, when the workspace built it.
fn real_worker() -> Option<PathBuf> {
    let deps = std::env::current_exe().ok()?.parent()?.to_path_buf();
    let name = format!("mochi-preview-worker{}", std::env::consts::EXE_SUFFIX);
    let worker = deps.parent()?.join(name);
    worker.is_file().then_some(worker)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_real_worker_reports_non_raw_files_as_unsupported() {
    let Some(worker) = real_worker() else {
        eprintln!("mochi-preview-worker is not built; run the workspace tests");
        return;
    };
    let library = Library::new();
    fs::write(
        library.root().join("fake.arw"),
        b"definitely not a raw file",
    )
    .unwrap();
    let generator = Arc::new(ProcessPreviewGenerator::new(
        WorkerCommand::new(worker),
        Duration::from_secs(30),
        2,
    ));
    library.index(generator).await;
    let asset = library.only_asset().await;
    let record = library
        .writer
        .call(move |db| db.preview(asset))
        .await
        .unwrap()
        .unwrap();
    assert!(
        matches!(
            &record,
            Some(PreviewRecord::Failed(PreviewFailure {
                kind: PreviewErrorKind::Unsupported,
                ..
            }))
        ),
        "{record:?}"
    );
    let preview_jobs = library
        .writer
        .call(|db| db.count_jobs(JobKind::PreviewGeneration))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(preview_jobs, 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_real_worker_previews_tiff_exports_in_the_processed_section() {
    let Some(worker) = real_worker() else {
        eprintln!("mochi-preview-worker is not built; run the workspace tests");
        return;
    };
    let library = Library::new();
    let original = library.root().join("IMG_0001-edit.TIF");
    image::RgbImage::from_fn(64, 48, |x, y| image::Rgb([x as u8 * 4, y as u8 * 5, 90]))
        .save_with_format(&original, image::ImageFormat::Tiff)
        .unwrap();
    let before = fs::read(&original).unwrap();
    let generator = Arc::new(ProcessPreviewGenerator::new(
        WorkerCommand::new(worker),
        Duration::from_secs(30),
        2,
    ));
    library.index(generator).await;
    let asset = library.only_asset().await;
    let record = library
        .writer
        .call(move |db| db.preview(asset))
        .await
        .unwrap()
        .unwrap();
    match &record {
        Some(PreviewRecord::Ready {
            origin, preview, ..
        }) => {
            assert_eq!(*origin, PreviewOrigin::Decoded);
            assert_eq!((preview.image.width, preview.image.height), (64, 48));
            assert!(library.cache.verify(&preview.path, &preview.image));
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(
        fs::read(&original).unwrap(),
        before,
        "the original is unchanged"
    );

    let pool = ReadPool::open(
        &library.directory.path().join("library.sqlite"),
        ReadPoolOptions::default(),
    )
    .unwrap();
    let reader = pool.get().unwrap();
    let section = |kind| {
        let filter = mochi_db::LibraryFilter {
            kind: Some(kind),
            ..Default::default()
        };
        reader
            .filtered_assets(&filter, None, 10)
            .unwrap()
            .assets
            .iter()
            .map(|tile| tile.asset_id)
            .collect::<Vec<_>>()
    };
    assert_eq!(section(mochi_core::MediaKind::Processed), vec![asset]);
    assert!(section(mochi_core::MediaKind::Raw).is_empty());
}

#[cfg(unix)]
mod faulty_workers {
    use std::time::{Duration, Instant};

    use mochi_app::{ProcessPreviewGenerator, WorkerCommand};
    use mochi_core::PathKey;
    use mochi_core::preview::{GeneratorFailure, PreviewGenerator, PreviewRequest};

    fn shell(script: &str, timeout: Duration) -> ProcessPreviewGenerator {
        let mut command = WorkerCommand::new("/bin/sh");
        command.args = vec!["-c".into(), script.into()];
        ProcessPreviewGenerator::new(command, timeout, 1)
    }

    fn request(id: u64) -> PreviewRequest {
        let key = PathKey::from_bytes(b"\x01/nowhere".to_vec());
        PreviewRequest {
            id,
            source: key.clone(),
            kind: mochi_core::MediaKind::Raw,
            preview_output: key.clone(),
            thumbnail_output: key,
        }
    }

    #[test]
    fn a_hung_worker_is_killed_at_the_time_limit_and_replaced() {
        let generator = shell("read line; sleep 30", Duration::from_millis(200));
        for id in 1..=2 {
            let started = Instant::now();
            assert_eq!(
                generator.generate(&request(id)),
                Err(GeneratorFailure::TimedOut)
            );
            assert!(started.elapsed() < Duration::from_secs(5));
        }
    }

    #[test]
    fn crashes_and_protocol_violations_are_reported() {
        let timeout = Duration::from_secs(5);
        assert_eq!(
            shell("read line; exit 3", timeout).generate(&request(1)),
            Err(GeneratorFailure::Crashed)
        );
        assert_eq!(
            shell("read line; echo not-json; sleep 5", timeout).generate(&request(1)),
            Err(GeneratorFailure::Protocol)
        );
        let wrong_id = r#"read line; echo '{"id":99,"result":{"failed":{"kind":"io","message":"x"}}}'; sleep 5"#;
        assert_eq!(
            shell(wrong_id, timeout).generate(&request(1)),
            Err(GeneratorFailure::Protocol)
        );
        let missing = WorkerCommand::new("/definitely/not/a/worker");
        assert_eq!(
            ProcessPreviewGenerator::new(missing, timeout, 1).generate(&request(1)),
            Err(GeneratorFailure::Unavailable)
        );
    }

    #[test]
    fn a_healthy_worker_is_reused_between_requests() {
        // Answers each request line with a failure carrying its id, and
        // counts how many processes were started.
        let marker = tempfile::NamedTempFile::new().unwrap();
        let script = format!(
            "echo started >> {}; while read line; do \
             id=$(echo \"$line\" | sed 's/.*\"id\":\\([0-9]*\\).*/\\1/'); \
             echo \"{{\\\"id\\\":$id,\\\"result\\\":{{\\\"failed\\\":{{\\\"kind\\\":\\\"io\\\",\\\"message\\\":\\\"x\\\"}}}}}}\"; \
             done",
            marker.path().display()
        );
        let generator = shell(&script, Duration::from_secs(5));
        for id in 1..=3 {
            assert!(generator.generate(&request(id)).is_ok());
        }
        let started = std::fs::read_to_string(marker.path()).unwrap();
        assert_eq!(started.lines().count(), 1);
    }
}

/// Full pipeline over a licensed RAW folder: `MOCHI_RAW_LIBRARY=<folder>`.
/// The folder is only read; the database and cache live in a temporary
/// directory. Afterwards every original is rehashed to prove it is unchanged.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn real_library_end_to_end() {
    use mochi_core::ContentHasher;

    let Ok(folder) = std::env::var("MOCHI_RAW_LIBRARY") else {
        eprintln!("MOCHI_RAW_LIBRARY is not set; skipping");
        return;
    };
    let Some(worker) = real_worker() else {
        panic!("mochi-preview-worker must be built for this test");
    };
    let directory = tempfile::tempdir().unwrap();
    let database = Database::open(&directory.path().join("library.sqlite")).unwrap();
    let (writer, _thread) = DatabaseWriter::spawn(database).unwrap();
    let cache = PreviewCache::new(directory.path().join("cache"));
    let config = RunnerConfig {
        lease_seconds: 120,
        heartbeat: Duration::from_millis(200),
        idle_poll: Duration::from_millis(50),
        recovery_interval: Duration::from_secs(5),
    };
    let concurrency = IndexingConcurrency::default();
    let limiter = concurrency.work_limiter.clone();
    let (mut runner, sources) =
        indexing_runner(writer.clone(), config, Arc::new(SystemClock), concurrency).unwrap();
    let generator = Arc::new(ProcessPreviewGenerator::new(
        WorkerCommand::new(worker),
        Duration::from_secs(60),
        2,
    ));
    register_previews(
        &mut runner,
        writer.clone(),
        cache.clone(),
        generator,
        limiter,
    )
    .unwrap();
    let (shutdown, signal) = shutdown_channel();
    let running = tokio::spawn(runner.run(signal));
    let started = std::time::Instant::now();
    sources
        .add_source(std::path::Path::new(&folder))
        .await
        .unwrap();
    loop {
        let pending = writer
            .call(|db| db.count_unfinished_jobs())
            .await
            .unwrap()
            .unwrap();
        if pending == 0 {
            break;
        }
        assert!(started.elapsed() < Duration::from_secs(3600));
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    let elapsed = started.elapsed();
    shutdown.shutdown();
    running.await.unwrap();

    let pool = ReadPool::open(
        &directory.path().join("library.sqlite"),
        ReadPoolOptions::default(),
    )
    .unwrap();
    let mut assets = Vec::new();
    let mut cursor = None;
    loop {
        let page = pool
            .get()
            .unwrap()
            .browse_assets(cursor.as_ref(), 200)
            .unwrap();
        assets.extend(page.assets.iter().map(|asset| asset.asset_id));
        match page.next {
            Some(next) => cursor = Some(next),
            None => break,
        }
    }
    let mut ready = 0;
    let mut failed = Vec::new();
    for &asset in &assets {
        let (record, candidates) = writer
            .call(move |db| (db.preview(asset), db.preview_candidates(asset)))
            .await
            .unwrap();
        match record.unwrap() {
            Some(PreviewRecord::Ready {
                preview, thumbnail, ..
            }) => {
                assert!(cache.verify(&preview.path, &preview.image));
                assert!(cache.verify(&thumbnail.path, &thumbnail.image));
                ready += 1;
            }
            other => failed.push(other),
        }
        // Originals are byte-identical to what was indexed.
        let (hash, copies) = candidates.unwrap().unwrap();
        for copy in copies {
            let path = path_from_key(&copy.source_root)
                .unwrap()
                .join(path_from_key(&copy.relative_path).unwrap());
            let rehashed = mochi_indexer::StreamingContentHasher
                .hash_path(&path, &mut |_| {})
                .unwrap();
            assert_eq!(rehashed, hash, "an original changed");
        }
    }
    eprintln!(
        "{} assets, {ready} previews, {} failures, {:.1} s: {failed:?}",
        assets.len(),
        failed.len(),
        elapsed.as_secs_f64()
    );
    assert!(!assets.is_empty());
    // Formats LibRaw cannot decode (for example JPEG XL DNG) are reported;
    // anything else is a bug.
    assert!(
        failed.iter().all(|record| matches!(
            record,
            Some(PreviewRecord::Failed(PreviewFailure {
                kind: PreviewErrorKind::Unsupported,
                ..
            }))
        )),
        "{failed:?}"
    );
}
