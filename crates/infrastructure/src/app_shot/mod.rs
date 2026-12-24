//! Screenshots of mobile apps running on a simulator or emulator (SPEC E2).
//!
//! The mobile counterpart of the headless-browser shot: build the app, install
//! it, launch it, take a picture of its first screen. Every step is
//! best-effort; a failure is logged and that platform yields no shot.

mod android;
mod ios;

use crate::deploy::mobile_tests::dart_packages;
use coxagent_application::ports::outbound::AppShot;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// A cold build of a mid-sized app.
const BUILD_TIMEOUT: Duration = Duration::from_secs(1200);
const STEP_TIMEOUT: Duration = Duration::from_secs(180);
/// Launch returns before the first frame; splash screens are not evidence.
const SETTLE: Duration = Duration::from_secs(6);
/// How often to look again while the screen is still blank. After the last
/// look a blank screen is the finding: the app does not come up.
const BLANK_RETRIES: u32 = 12;

/// Take pictures until one shows more than a blank screen, then one more: the
/// first real frame is often a logo or a half-loaded view.
async fn first_real_frame<F, Fut>(pause: Duration, mut snap: F) -> Option<Vec<u8>>
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = Option<Vec<u8>>>,
{
    for _ in 0..BLANK_RETRIES {
        tokio::time::sleep(pause).await;
        if !looks_blank(&snap().await?) {
            break;
        }
    }
    tokio::time::sleep(pause).await;
    snap().await
}

/// Whether a PNG has next to no detail, judged by how well it compressed: a
/// flat screen with a status bar takes about 0.02 bytes per pixel.
fn looks_blank(png: &[u8]) -> bool {
    let dimension = |at: usize| {
        png.get(at..at + 4)
            .and_then(|b| b.try_into().ok())
            .map_or(0, u32::from_be_bytes)
    };
    let pixels = u64::from(dimension(16)) * u64::from(dimension(20));
    (png.len() as u64) * 33 < pixels
}

/// Projects share the one virtual device per platform.
static DEVICES: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// One shot per platform the project in `work_dir` builds for.
pub async fn capture_app(work_dir: &Path) -> Vec<AppShot> {
    let _devices = DEVICES.lock().await;
    let mut shots = Vec::new();
    if let Some(png) = ios::capture(work_dir).await {
        shots.push(AppShot {
            platform: "ios",
            png,
        });
    }
    if let Some(png) = android::capture(work_dir).await {
        shots.push(AppShot {
            platform: "android",
            png,
        });
    }
    shots
}

fn is_flutter_repo(work_dir: &Path) -> bool {
    !dart_packages(work_dir).is_empty()
}

/// The Flutter app package that ships for `platform` (`ios` or `android`).
fn flutter_app(work_dir: &Path, platform: &str) -> Option<PathBuf> {
    dart_packages(work_dir)
        .into_iter()
        .find(|p| p.join("lib/main.dart").is_file() && p.join(platform).is_dir())
}

async fn run(dir: &Path, cmd: &str, args: &[&str], limit: Duration) -> Option<Vec<u8>> {
    let child = crate::proc::low_priority(cmd)
        .args(args)
        .current_dir(dir)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .ok()?;
    let leader = child.id();
    let Ok(done) = tokio::time::timeout(limit, child.wait_with_output()).await else {
        if let Some(pid) = leader {
            crate::proc::kill_group(pid);
        }
        tracing::warn!("app shot: {cmd} {} timed out", args.join(" "));
        return None;
    };
    let out = done.ok()?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        tracing::warn!(
            "app shot: {cmd} {} failed: {}",
            args.join(" "),
            err.lines().last().unwrap_or_default()
        );
        return None;
    }
    Some(out.stdout)
}

async fn run_text(dir: &Path, cmd: &str, args: &[&str], limit: Duration) -> Option<String> {
    run(dir, cmd, args, limit)
        .await
        .map(|b| String::from_utf8_lossy(&b).trim().to_owned())
}

#[cfg(test)]
#[allow(clippy::expect_used)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_repo_without_an_app_captures_nothing() {
        let ws = tempfile::tempdir().expect("tmp");
        assert!(capture_app(ws.path()).await.is_empty());
    }

    fn png(width: u32, height: u32, size: usize) -> Vec<u8> {
        let mut p = vec![0; size];
        p[16..20].copy_from_slice(&width.to_be_bytes());
        p[20..24].copy_from_slice(&height.to_be_bytes());
        p
    }

    #[tokio::test]
    async fn a_blank_screen_is_retried_and_kept_only_if_it_stays_blank() {
        // Sizes measured on a launching Flutter app and on a camera app.
        let (blank, real) = (png(1206, 2622, 72_153), png(1206, 2622, 2_382_456));
        let logo = png(1206, 2622, 200_000);
        let mut frames = vec![real.clone(), logo, blank.clone(), blank.clone()];
        let got = first_real_frame(Duration::ZERO, || std::future::ready(frames.pop())).await;
        assert_eq!(got, Some(real));
        let got =
            first_real_frame(Duration::ZERO, || std::future::ready(Some(blank.clone()))).await;
        assert_eq!(got, Some(blank.clone()));
    }

    #[test]
    fn the_flutter_app_is_the_package_with_an_entry_point_for_the_platform() {
        let ws = tempfile::tempdir().expect("tmp");
        assert!(!is_flutter_repo(ws.path()));
        for d in ["app/lib", "app/ios", "packages/domain/lib"] {
            std::fs::create_dir_all(ws.path().join(d)).expect("mkdir");
        }
        for f in [
            "app/pubspec.yaml",
            "app/lib/main.dart",
            "packages/domain/pubspec.yaml",
        ] {
            std::fs::write(ws.path().join(f), "").expect("write");
        }
        assert!(is_flutter_repo(ws.path()));
        assert_eq!(flutter_app(ws.path(), "ios"), Some(ws.path().join("app")));
        assert_eq!(flutter_app(ws.path(), "android"), None);
    }

    /// `MOBILE_REPO=<checkout> SHOT_DIR=<dir>`, run with `--ignored`.
    #[tokio::test]
    #[ignore = "builds and runs a real app on simulators"]
    async fn real_app() {
        let repo = PathBuf::from(std::env::var("MOBILE_REPO").expect("MOBILE_REPO"));
        let out = PathBuf::from(std::env::var("SHOT_DIR").expect("SHOT_DIR"));
        let only = std::env::var("SHOT_PLATFORM").unwrap_or_default();
        let shots = match only.as_str() {
            "android" => android::capture(&repo).await.map(|p| ("android", p)),
            "ios" => ios::capture(&repo).await.map(|p| ("ios", p)),
            _ => panic!("SHOT_PLATFORM"),
        };
        let (platform, png) = shots.expect("a screenshot");
        std::fs::write(out.join(format!("{platform}.png")), png).expect("write");
    }
}
