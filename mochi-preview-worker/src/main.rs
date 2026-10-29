use std::io;
use std::process::ExitCode;

fn main() -> ExitCode {
    let mut input = io::stdin().lock();
    let mut output = io::stdout().lock();
    match mochi_preview_worker::serve(&mut input, &mut output) {
        Ok(()) => ExitCode::SUCCESS,
        // The supervisor sees the closed pipe and restarts the worker.
        Err(_) => ExitCode::FAILURE,
    }
}
