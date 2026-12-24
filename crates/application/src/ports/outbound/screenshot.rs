//! `ScreenshotPort` — capture a URL to PNG bytes for visual QA. Optional
//! capability: hosts without a headless browser simply skip the pass.
//!
//! Returns bytes rather than writing a file: the temp file was the adapter's
//! implementation detail, and handing it back forced the CALLER to do
//! filesystem IO the application layer is not allowed.

use async_trait::async_trait;

#[async_trait]
pub trait ScreenshotPort: Send + Sync {
    /// Capture `url` as a PNG. `None` = could not capture (no browser,
    /// timeout) — callers treat that as "skip visual QA".
    async fn capture(&self, url: &str) -> Option<Vec<u8>>;

    /// Capture `url`'s rendered DOM as HTML (after JS ran). Text-only agents
    /// cannot read pixels; this is the eye they CAN use — what is actually on
    /// the screen, as text. `None` = unsupported/failed, callers skip.
    async fn capture_dom(&self, _url: &str) -> Option<String> {
        None
    }

    /// Build the mobile app in `work_dir`, run it on a simulator and capture
    /// its first screen. `None` = not a mobile app, or it could not run here.
    async fn capture_app(&self, _work_dir: &std::path::Path) -> Option<Vec<u8>> {
        None
    }
}
