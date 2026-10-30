//! Tie child processes to the application's lifetime (plan §2.3, ADR 0027).
//!
//! On Windows, children join a Job Object created with
//! `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`: when Mochi exits for any reason,
//! including a crash, Windows closes the job handle and terminates every
//! `llama-server` in it, so none keeps holding VRAM or files.
//!
//! Linux has no safe equivalent: the parent-death signal needs `unsafe`
//! code between fork and exec, and fires when the spawning thread exits
//! rather than the process. Instead each contained child is recorded in a
//! registry folder as a file named by its process id holding its program
//! path. [`ChildContainment::terminate_all`] kills them when Mochi quits,
//! and the next launch kills any a crash left running. A recorded process
//! is killed only while `/proc` still shows it running the recorded
//! program, so a reused process id is never touched.
//!
//! Elsewhere children are only killed when their supervisor drops them.

use std::io;
use std::path::Path;
#[cfg(target_os = "linux")]
use std::path::PathBuf;
use std::process::Child;

pub struct ChildContainment {
    #[cfg(windows)]
    job: win32job::Job,
    #[cfg(target_os = "linux")]
    registry: PathBuf,
}

impl ChildContainment {
    /// `registry` is a folder Mochi owns where children are recorded. Call
    /// [`Self::terminate_all`] right away to stop children an earlier run
    /// left behind.
    pub fn new(registry: &Path) -> io::Result<Self> {
        #[cfg(windows)]
        {
            let _ = registry;
            let job = win32job::Job::create().map_err(io::Error::other)?;
            let mut limits = job.query_extended_limit_info().map_err(io::Error::other)?;
            limits.limit_kill_on_job_close();
            job.set_extended_limit_info(&limits)
                .map_err(io::Error::other)?;
            Ok(Self { job })
        }
        #[cfg(target_os = "linux")]
        {
            std::fs::create_dir_all(registry)?;
            Ok(Self {
                registry: registry.to_path_buf(),
            })
        }
        #[cfg(not(any(windows, target_os = "linux")))]
        {
            let _ = registry;
            Ok(Self {})
        }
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
        #[cfg(target_os = "linux")]
        {
            self.prune();
            let program = linux::program(child.id())
                .ok_or_else(|| io::Error::other("the child's program could not be read"))?;
            std::fs::write(
                self.registry.join(child.id().to_string()),
                program.as_os_str().as_encoded_bytes(),
            )
        }
        #[cfg(not(any(windows, target_os = "linux")))]
        {
            let _ = child;
            Ok(())
        }
    }

    /// Kill every recorded child still running its recorded program and
    /// clear the registry. Returns how many were killed. Windows needs no
    /// call: closing the job at exit kills its members.
    pub fn terminate_all(&self) -> usize {
        #[cfg(target_os = "linux")]
        {
            let mut killed = 0;
            for (path, pid, program) in self.entries() {
                if linux::program(pid).is_some_and(|running| running == program) && linux::kill(pid)
                {
                    killed += 1;
                }
                let _ = std::fs::remove_file(path);
            }
            killed
        }
        #[cfg(not(target_os = "linux"))]
        0
    }

    /// Whether children die with the application even when it crashes.
    #[must_use]
    pub const fn kills_children_on_exit() -> bool {
        cfg!(windows)
    }

    /// Forget recorded children that have exited, such as a runtime stopped
    /// while idle.
    #[cfg(target_os = "linux")]
    fn prune(&self) {
        for (path, pid, program) in self.entries() {
            if linux::program(pid).is_none_or(|running| running != program) {
                let _ = std::fs::remove_file(path);
            }
        }
    }

    /// `(file, process id, program)` for each recorded child.
    #[cfg(target_os = "linux")]
    fn entries(&self) -> Vec<(PathBuf, u32, PathBuf)> {
        let Ok(entries) = std::fs::read_dir(&self.registry) else {
            return Vec::new();
        };
        entries
            .filter_map(Result::ok)
            .filter_map(|entry| {
                let path = entry.path();
                let pid = entry.file_name().to_str()?.parse().ok();
                let program = std::fs::read(&path).ok().map(|bytes| {
                    use std::os::unix::ffi::OsStringExt;
                    PathBuf::from(std::ffi::OsString::from_vec(bytes))
                });
                match (pid, program) {
                    (Some(pid), Some(program)) => Some((path, pid, program)),
                    // Unreadable entries are removed.
                    _ => {
                        let _ = std::fs::remove_file(&path);
                        None
                    }
                }
            })
            .collect()
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use std::path::PathBuf;

    /// The program a process is running, without the ` (deleted)` mark the
    /// kernel adds after its file was replaced.
    pub(super) fn program(pid: u32) -> Option<PathBuf> {
        let link = std::fs::read_link(format!("/proc/{pid}/exe")).ok()?;
        let text = link.to_string_lossy();
        Some(PathBuf::from(
            text.strip_suffix(" (deleted)").unwrap_or(&text).to_owned(),
        ))
    }

    pub(super) fn kill(pid: u32) -> bool {
        let Some(pid) = i32::try_from(pid)
            .ok()
            .and_then(rustix::process::Pid::from_raw)
        else {
            return false;
        };
        rustix::process::kill_process(pid, rustix::process::Signal::KILL).is_ok()
    }
}

#[cfg(test)]
mod tests {
    use std::process::{Command, Stdio};

    use super::ChildContainment;

    fn long_child() -> std::process::Child {
        let mut command = if cfg!(windows) {
            let mut command = Command::new("cmd");
            command.args(["/C", "ping -n 30 127.0.0.1 >NUL"]);
            command
        } else {
            let mut command = Command::new("sleep");
            command.arg("30");
            command
        };
        command
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap()
    }

    #[test]
    fn contained_children_die_when_the_containment_drops() {
        let registry = tempfile::tempdir().unwrap();
        let containment = ChildContainment::new(registry.path()).unwrap();
        let mut child = long_child();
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

    #[cfg(target_os = "linux")]
    #[test]
    fn quitting_kills_recorded_children_and_clears_the_registry() {
        let registry = tempfile::tempdir().unwrap();
        let containment = ChildContainment::new(registry.path()).unwrap();
        let mut child = long_child();
        containment.contain(&child).unwrap();
        assert_eq!(std::fs::read_dir(registry.path()).unwrap().count(), 1);
        assert_eq!(containment.terminate_all(), 1);
        let status = child.wait().unwrap();
        assert!(!status.success(), "the child was killed");
        assert_eq!(std::fs::read_dir(registry.path()).unwrap().count(), 0);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn the_next_launch_kills_children_a_crash_left_running() {
        let registry = tempfile::tempdir().unwrap();
        let crashed = ChildContainment::new(registry.path()).unwrap();
        let mut child = long_child();
        crashed.contain(&child).unwrap();
        // A crash skips `terminate_all`; the next launch cleans up.
        std::mem::forget(crashed);
        let next = ChildContainment::new(registry.path()).unwrap();
        assert_eq!(next.terminate_all(), 1);
        assert!(!child.wait().unwrap().success());
        assert_eq!(std::fs::read_dir(registry.path()).unwrap().count(), 0);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_reused_process_id_is_never_killed() {
        let registry = tempfile::tempdir().unwrap();
        let mut child = long_child();
        // Recorded as running another program: the id now belongs to
        // something else, which must survive.
        std::fs::write(
            registry.path().join(child.id().to_string()),
            "/opt/other/llama-server",
        )
        .unwrap();
        std::fs::write(registry.path().join("not-a-pid"), "x").unwrap();
        let containment = ChildContainment::new(registry.path()).unwrap();
        assert_eq!(containment.terminate_all(), 0);
        assert!(
            child.try_wait().unwrap().is_none(),
            "the child is still running"
        );
        assert_eq!(std::fs::read_dir(registry.path()).unwrap().count(), 0);
        child.kill().unwrap();
        child.wait().unwrap();
    }
}
