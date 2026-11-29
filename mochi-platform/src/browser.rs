//! Opening a web page in the user's default browser.

use std::io;
use std::process::Stdio;

use crate::process::background_command;
use crate::wine_lightroom::without_appimage_environment;

/// Open an `https://` page in the default browser. Other schemes are
/// refused so a caller can never hand the system a file or program.
pub fn open_web_page(url: &str) -> io::Result<()> {
    if !is_web_page(url) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "only https:// pages can be opened",
        ));
    }
    let mut command = if cfg!(windows) {
        let mut command = background_command("rundll32.exe");
        command.arg("url.dll,FileProtocolHandler").arg(url);
        command
    } else if cfg!(target_os = "macos") {
        let mut command = background_command("open");
        command.arg(url);
        command
    } else {
        let mut command = background_command("xdg-open");
        command.arg(url);
        command
    };
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    without_appimage_environment(&mut command);
    let mut child = command.spawn()?;
    // Reap the launcher when it exits so it never lingers as a zombie.
    std::thread::Builder::new()
        .name("browser-reaper".to_owned())
        .spawn(move || {
            let _ = child.wait();
        })
        .map(drop)
}

fn is_web_page(url: &str) -> bool {
    url.strip_prefix("https://").is_some_and(|rest| {
        !rest.is_empty()
            && !rest.starts_with('/')
            && url
                .chars()
                .all(|character| character.is_ascii_graphic() && character != '"')
    })
}

#[cfg(test)]
mod tests {
    use super::is_web_page;

    #[test]
    fn only_plain_https_pages_are_opened() {
        assert!(is_web_page("https://ko-fi.com/v1nceent"));
        assert!(!is_web_page("http://ko-fi.com/v1nceent"));
        assert!(!is_web_page("file:///etc/passwd"));
        assert!(!is_web_page("https://"));
        assert!(!is_web_page("https:///etc/passwd"));
        assert!(!is_web_page("https://example.com/a b"));
        assert!(!is_web_page("-https://example.com"));
    }
}
