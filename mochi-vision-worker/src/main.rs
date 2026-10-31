use std::ffi::OsString;
use std::io;
use std::path::PathBuf;
use std::process::ExitCode;

use mochi_vision_worker::{OnnxEmbedder, serve};

/// `mochi-vision-worker --runtime <onnxruntime library> --model <model.onnx> --threads <n>`
fn main() -> ExitCode {
    let Some((runtime, model, threads)) = arguments(std::env::args_os().skip(1)) else {
        eprintln!(
            "usage: mochi-vision-worker --runtime <library> --model <model.onnx> --threads <n>"
        );
        return ExitCode::from(2);
    };
    let mut embedder = OnnxEmbedder::load(&runtime, &model, threads);
    let mut input = io::stdin().lock();
    let mut output = io::stdout().lock();
    match serve(&mut input, &mut output, &mut embedder) {
        Ok(()) => ExitCode::SUCCESS,
        // The supervisor sees the closed pipe and restarts the worker.
        Err(_) => ExitCode::FAILURE,
    }
}

fn arguments(mut args: impl Iterator<Item = OsString>) -> Option<(PathBuf, PathBuf, usize)> {
    let (mut runtime, mut model, mut threads) = (None, None, None);
    while let Some(flag) = args.next() {
        let value = args.next()?;
        match flag.to_str()? {
            "--runtime" => runtime = Some(PathBuf::from(value)),
            "--model" => model = Some(PathBuf::from(value)),
            "--threads" => threads = value.to_str()?.parse::<usize>().ok().filter(|n| *n > 0),
            _ => return None,
        }
    }
    Some((runtime?, model?, threads?))
}
