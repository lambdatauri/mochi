//! Tie child processes to the application's lifetime (plan §2.3).
//!
//! On Windows, children join a Job Object created with
//! `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`: when Mochi exits for any reason,
//! including a crash, Windows closes the job handle and terminates every
//! `llama-server` and preview worker in it, so none keeps holding VRAM or
//! files. Unix process-group containment is not implemented yet; there,
//! children are only killed when their supervisor drops them.

use std::io;
use std::process::Child;

pub struct ChildContainment {
    #[cfg(windows)]
    job: win32job::Job,
}

impl ChildContainment {
    pub fn new() -> io::Result<Self> {
        #[cfg(windows)]
        {
            let job = win32job::Job::create().map_err(io::Error::other)?;
            let mut limits = job.query_extended_limit_info().map_err(io::Error::other)?;
            limits.limit_kill_on_job_close();
            job.set_extended_limit_info(&limits)
                .map_err(io::Error::other)?;
            Ok(Self { job })
        }
        #[cfg(not(windows))]
        Ok(Self {})
    }

    /// Place `child` in the application's job. Call right after spawning.
    pub fn contain(&self, child: &Child) -> io::Result<()> {
        #[cfg(windows)]
        {
            use std::os::windows::io::AsRawHandle;
            self.job
                .assign_process(child.as_raw_handle() as isize)
                .map_err(io::Error::other)
        }
        #[cfg(not(windows))]
        {
            let _ = child;
            Ok(())
        }
    }

    /// Whether children really die with the application on this platform.
    #[must_use]
    pub const fn kills_children_on_exit() -> bool {
        cfg!(windows)
    }
}

#[cfg(test)]
mod tests {
    use std::process::{Command, Stdio};

    use super::ChildContainment;

    #[test]
    fn contained_children_die_when_the_containment_drops() {
        let containment = ChildContainment::new().unwrap();
        let mut command = if cfg!(windows) {
            let mut command = Command::new("cmd");
            command.args(["/C", "ping -n 30 127.0.0.1 >NUL"]);
            command
        } else {
            let mut command = Command::new("sleep");
            command.arg("30");
            command
        };
        let mut child = command
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        containment.contain(&child).unwrap();
        #[cfg(windows)]
        drop(containment);
        if ChildContainment::kills_children_on_exit() {
            let started = std::time::Instant::now();
            // Windows terminates job members with exit code 0, so only the
            // timing shows the 30-second child was killed.
            child.wait().unwrap();
            assert!(started.elapsed() < std::time::Duration::from_secs(10));
        } else {
            child.kill().unwrap();
            child.wait().unwrap();
        }
    }
}
