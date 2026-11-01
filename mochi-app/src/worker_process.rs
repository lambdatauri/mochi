//! Supervision shared by the isolated worker processes: the LibRaw preview
//! worker (plan §5.1) and the ONNX Runtime vision worker (plan §6.7). Each
//! speaks one JSON object per line in each direction.

use std::ffi::OsString;
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::sync::{Condvar, Mutex, PoisonError};
use std::time::Duration;

use serde::Serialize;
use serde::de::DeserializeOwned;

/// Longest response line accepted from a worker.
const MAX_RESPONSE_BYTES: usize = 1024 * 1024;

/// How to start a worker process.
#[derive(Clone, Debug)]
pub struct WorkerCommand {
    pub program: PathBuf,
    pub args: Vec<OsString>,
}

impl WorkerCommand {
    #[must_use]
    pub fn new(program: impl Into<PathBuf>) -> Self {
        Self {
            program: program.into(),
            args: Vec::new(),
        }
    }
}

/// A request or response line, matched by id.
pub(crate) trait Message {
    fn id(&self) -> u64;
}

/// Why a worker produced no response. Each worker kind maps this onto its
/// own public failure type.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ProcessFailure {
    TimedOut,
    Crashed,
    Unavailable,
    Protocol,
}

/// Up to `max_workers` processes of one kind. A worker that times out,
/// crashes, or breaks the protocol is killed and replaced on the next
/// request, so one bad input cannot stall or crash the application.
pub(crate) struct WorkerPool {
    command: WorkerCommand,
    timeout: Duration,
    max_workers: usize,
    /// Names the reader threads, which helps when debugging.
    thread_name: &'static str,
    idle: Mutex<Vec<WorkerProcess>>,
    busy: Mutex<usize>,
    released: Condvar,
}

impl WorkerPool {
    pub(crate) fn new(
        command: WorkerCommand,
        timeout: Duration,
        max_workers: usize,
        thread_name: &'static str,
    ) -> Self {
        Self {
            command,
            timeout,
            max_workers: max_workers.max(1),
            thread_name,
            idle: Mutex::new(Vec::new()),
            busy: Mutex::new(0),
            released: Condvar::new(),
        }
    }

    /// Send `request` to an idle or new worker and wait for its response.
    pub(crate) fn run<Q, A>(&self, request: &Q) -> Result<A, ProcessFailure>
    where
        Q: Serialize + Message,
        A: DeserializeOwned + Message,
    {
        self.acquire_slot();
        let outcome = self.checkout().and_then(|mut worker| {
            match worker.exchange::<Q, A>(request, self.timeout) {
                Ok(response) if response.id() == request.id() => {
                    self.idle
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .push(worker);
                    Ok(response)
                }
                // Dropping the worker kills it.
                Ok(_) => Err(ProcessFailure::Protocol),
                Err(failure) => Err(failure),
            }
        });
        self.release_slot();
        outcome
    }

    fn acquire_slot(&self) {
        let mut busy = self.busy.lock().unwrap_or_else(PoisonError::into_inner);
        while *busy >= self.max_workers {
            busy = self
                .released
                .wait(busy)
                .unwrap_or_else(PoisonError::into_inner);
        }
        *busy += 1;
    }

    fn release_slot(&self) {
        *self.busy.lock().unwrap_or_else(PoisonError::into_inner) -= 1;
        self.released.notify_one();
    }

    fn checkout(&self) -> Result<WorkerProcess, ProcessFailure> {
        let idle = self
            .idle
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .pop();
        match idle {
            Some(worker) => Ok(worker),
            None => WorkerProcess::spawn(&self.command, self.thread_name),
        }
    }
}

struct WorkerProcess {
    child: Child,
    stdin: ChildStdin,
    lines: Receiver<Option<String>>,
}

impl WorkerProcess {
    fn spawn(command: &WorkerCommand, thread_name: &str) -> Result<Self, ProcessFailure> {
        let mut child = mochi_platform::background_command(&command.program)
            .args(&command.args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| ProcessFailure::Unavailable)?;
        let (Some(stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
            let _ = child.kill();
            let _ = child.wait();
            return Err(ProcessFailure::Unavailable);
        };
        let (sender, lines) = mpsc::channel();
        std::thread::Builder::new()
            .name(thread_name.to_owned())
            .spawn(move || {
                let mut reader = BufReader::new(stdout);
                loop {
                    let mut line = Vec::new();
                    let read = std::io::Read::take(&mut reader, MAX_RESPONSE_BYTES as u64 + 1)
                        .read_until(b'\n', &mut line);
                    let message = match read {
                        Ok(0) | Err(_) => None,
                        Ok(_) if line.len() > MAX_RESPONSE_BYTES => None,
                        Ok(_) => String::from_utf8(line).ok(),
                    };
                    let stop = message.is_none();
                    if sender.send(message).is_err() || stop {
                        return;
                    }
                }
            })
            .map_err(|_| ProcessFailure::Unavailable)?;
        Ok(Self {
            child,
            stdin,
            lines,
        })
    }

    fn exchange<Q: Serialize, A: DeserializeOwned>(
        &mut self,
        request: &Q,
        timeout: Duration,
    ) -> Result<A, ProcessFailure> {
        let mut line = serde_json::to_vec(request).map_err(|_| ProcessFailure::Protocol)?;
        line.push(b'\n');
        self.stdin
            .write_all(&line)
            .and_then(|()| self.stdin.flush())
            .map_err(|_| ProcessFailure::Crashed)?;
        match self.lines.recv_timeout(timeout) {
            Ok(Some(line)) => serde_json::from_str(&line).map_err(|_| ProcessFailure::Protocol),
            Ok(None) | Err(RecvTimeoutError::Disconnected) => Err(ProcessFailure::Crashed),
            Err(RecvTimeoutError::Timeout) => Err(ProcessFailure::TimedOut),
        }
    }
}

impl Drop for WorkerProcess {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
