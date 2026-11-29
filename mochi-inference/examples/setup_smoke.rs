//! End-to-end setup check with real artifacts, into a scratch cache:
//! `cargo run --release -p mochi-inference --example setup_smoke -- <artifact folder> <scratch cache> <cpu|cuda> <jpeg>`
//! Finds, verifies, and installs the pinned files, then analyzes one image
//! through `InferenceService` with the chosen preferred backend.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::Instant;

use mochi_inference::setup::{discover, install_runtimes, verify_models};
use mochi_inference::{Backend, InferenceService, InferenceSetup};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [folder, cache, backend, image] = args.as_slice() else {
        eprintln!("usage: setup_smoke <artifact folder> <scratch cache> <cpu|cuda> <jpeg>");
        std::process::exit(2);
    };
    let cancel = AtomicBool::new(false);
    let mut last = String::new();
    let mut progress = |step: &str, _: u64, _: u64| {
        if step != last {
            println!("… {step}");
            last = step.to_owned();
        }
    };
    let started = Instant::now();
    let found = discover(PathBuf::from(folder).as_path());
    println!("found {} pinned files", found.len());
    let (pin, model) = verify_models(&found, &cancel, &mut progress)
        .expect("model verification ran")
        .into_iter()
        .next()
        .expect("a model and its projector are present");
    println!("model: {}", pin.name);
    let runtimes = install_runtimes(
        &found,
        PathBuf::from(cache).as_path(),
        &[],
        &cancel,
        &mut progress,
    )
    .expect("runtimes installed");
    println!(
        "verified and installed {} runtimes in {:.1} s",
        runtimes.len(),
        started.elapsed().as_secs_f64()
    );
    let setup = InferenceSetup {
        model: model.model,
        projector: model.projector,
        image_max_tokens: pin.image_max_tokens,
        preferred: Backend::parse(backend).expect("cpu or cuda"),
        runtimes: runtimes.into_iter().map(|(_, runtime)| runtime).collect(),
        logs_dir: PathBuf::from(cache),
    };
    let service = InferenceService::new(Arc::new(|_| {}));
    let jpeg = std::fs::read(image).expect("image is readable");
    let started = Instant::now();
    match service.analyze(&setup, &jpeg) {
        Ok((analysis, used)) => println!(
            "{} in {:.1} s (including start) | {:?} | {}",
            used.as_str(),
            started.elapsed().as_secs_f64(),
            analysis.categories,
            analysis.description
        ),
        Err(error) => println!("failed: {error}"),
    }
    println!("status: {:?}", service.status());
}
