//! The About section's one outside link.

use crate::shell::CommandResult;

/// The author's support page. Fixed here so the frontend cannot open any
/// other address.
pub const SUPPORT_PAGE: &str = "https://ko-fi.com/v1nceent";

/// Open the support page in the default browser.
#[tauri::command]
pub async fn open_support_page() -> CommandResult<()> {
    tauri::async_runtime::spawn_blocking(|| mochi_platform::open_web_page(SUPPORT_PAGE))
        .await
        .map_err(|error| {
            tracing::warn!(%error, "support page task failed");
            "The page could not be opened.".to_owned()
        })?
        .map_err(|error| {
            tracing::warn!(%error, "support page could not be opened");
            "The page could not be opened.".to_owned()
        })
}
