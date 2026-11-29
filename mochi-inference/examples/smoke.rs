//! Native smoke test of the sidecar with real artifacts:
//! `cargo run --release -p mochi-inference --example smoke -- <server> <model> <mmproj> <cpu|cuda> <image tokens> <log> <jpeg>...`
//! Prints each normalized analysis and its latency; nothing is stored.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use mochi_inference::{Backend, LaunchConfig, LlamaServer};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [server, model, projector, backend, tokens, log, images @ ..] = args.as_slice() else {
        eprintln!(
            "usage: smoke <server> <model> <mmproj> <cpu|cuda> <image tokens> <log> <jpeg>..."
        );
        std::process::exit(2);
    };
    let config = LaunchConfig {
        server: PathBuf::from(server),
        model: PathBuf::from(model),
        projector: PathBuf::from(projector),
        image_max_tokens: tokens.parse().expect("image tokens is a number"),
        backend: Backend::parse(backend).expect("backend is cpu or cuda"),
        log_file: PathBuf::from(log),
        startup_timeout: Duration::from_secs(300),
        request_timeout: Duration::from_secs(600),
    };
    let started = Instant::now();
    let mut server = match LlamaServer::start(&config, &|_| {}) {
        Ok(server) => server,
        Err(error) => {
            eprintln!("start failed: {error}");
            std::process::exit(1);
        }
    };
    println!(
        "ready on {} in {:.1} s",
        server.backend().as_str(),
        started.elapsed().as_secs_f64()
    );
    for image in images {
        let bytes = std::fs::read(image).expect("image is readable");
        let started = Instant::now();
        match server.analyze(&bytes) {
            Ok(analysis) => println!(
                "{:.2} s | {:?} | {} | {}",
                started.elapsed().as_secs_f64(),
                analysis.categories,
                analysis.tags.join(", "),
                analysis.description
            ),
            Err(error) => println!("{:.2} s | failed: {error}", started.elapsed().as_secs_f64()),
        }
    }
}
