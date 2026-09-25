//! Starting helper processes without visible windows.

use std::ffi::OsStr;
use std::process::Command;

/// A command for a background helper. On Windows the child gets no console
/// window, so console programs such as the preview worker or `nvidia-smi`
/// do not flash a terminal while Loupe works.
pub fn background_command(program: impl AsRef<OsStr>) -> Command {
    #[allow(unused_mut)]
    let mut command = Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    command
}

#[cfg(test)]
mod tests {
    #[test]
    fn background_commands_still_run_and_capture_output() {
        let output = if cfg!(windows) {
            super::background_command("cmd")
                .args(["/C", "echo hi"])
                .output()
        } else {
            super::background_command("sh")
                .args(["-c", "echo hi"])
                .output()
        }
        .unwrap();
        assert!(output.status.success());
        assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "hi");
    }
}
