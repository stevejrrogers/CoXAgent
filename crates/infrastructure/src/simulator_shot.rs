//! Screenshot of an iOS app running on a simulator (SPEC Phase E2).
//!
//! The mobile counterpart of the headless-browser shot: build the app,
//! install it, launch it, take a picture. Prefers a simulator that is off, and
//! shuts it down again, so a device someone is using is left alone.

use crate::deploy::mobile_tests::dart_packages;
use crate::deploy::xcode_project::{iphones, XcodeProject};
use std::hash::{Hash as _, Hasher as _};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// A cold build of a mid-sized app.
const BUILD_TIMEOUT: Duration = Duration::from_secs(1200);
const STEP_TIMEOUT: Duration = Duration::from_secs(180);
/// Launch returns before the first frame; splash screens are not evidence.
const SETTLE: Duration = Duration::from_secs(6);

async fn run(cmd: &str, args: &[&str], limit: Duration) -> Option<String> {
    let child = crate::proc::low_priority(cmd)
        .args(args)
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
        tracing::warn!("simulator shot: {cmd} {} timed out", args.join(" "));
        return None;
    };
    let out = done.ok()?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        tracing::warn!(
            "simulator shot: {cmd} {} failed: {}",
            args.join(" "),
            err.lines().last().unwrap_or_default()
        );
        return None;
    }
    Some(String::from_utf8_lossy(&out.stdout).into_owned())
}

async fn simctl(args: &[&str]) -> Option<String> {
    let mut full = vec!["simctl"];
    full.extend(args);
    run("xcrun", &full, STEP_TIMEOUT).await
}

/// The built `.app` under a derived-data directory.
fn built_app(derived: &Path) -> Option<PathBuf> {
    std::fs::read_dir(derived.join("Build/Products"))
        .ok()?
        .flatten()
        .filter(|d| {
            d.file_name()
                .to_string_lossy()
                .ends_with("-iphonesimulator")
        })
        .flat_map(|d| std::fs::read_dir(d.path()).into_iter().flatten().flatten())
        .map(|e| e.path())
        .find(|p| {
            p.extension().is_some_and(|e| e == "app")
                && !p.to_string_lossy().ends_with("-Runner.app")
        })
}

/// PNG of the app in `work_dir`, or `None` when it is not an iOS app or any
/// step fails. Callers skip visual QA then.
pub async fn capture_ios_app(work_dir: &Path) -> Option<Vec<u8>> {
    if !dart_packages(work_dir).is_empty() {
        return None; // Flutter's Xcode project needs generated files.
    }
    let project = [work_dir.to_path_buf(), work_dir.join("ios")]
        .iter()
        .find_map(|d| XcodeProject::in_dir(work_dir, d))
        .filter(|p| p.is_ios)?;
    let scheme = project.runnable_scheme()?;
    let devices = simctl(&["list", "devices", "available"]).await?;
    let phones = iphones(&devices);
    let device = phones.iter().rfind(|p| !p.booted).or(phones.last())?;

    let _slot = crate::proc::heavy_slot().await;
    // One per project, kept between runs so builds stay incremental, and
    // outside the repository so it can never be committed.
    let mut id = std::collections::hash_map::DefaultHasher::new();
    work_dir.hash(&mut id);
    let derived = std::env::temp_dir().join(format!("cox-ios-derived-{:x}", id.finish()));
    let container = work_dir.join(&project.container);
    run(
        "xcodebuild",
        &[
            "build",
            "-quiet",
            project.flag,
            &container.to_string_lossy(),
            "-scheme",
            &scheme,
            "-destination",
            &format!("platform=iOS Simulator,id={}", device.udid),
            "-derivedDataPath",
            &derived.to_string_lossy(),
            "CODE_SIGNING_ALLOWED=NO",
        ],
        BUILD_TIMEOUT,
    )
    .await?;
    let app = built_app(&derived)?;
    let bundle = run(
        "plutil",
        &[
            "-extract",
            "CFBundleIdentifier",
            "raw",
            &app.join("Info.plist").to_string_lossy(),
        ],
        STEP_TIMEOUT,
    )
    .await?;

    let shot = shoot(&device.udid, &app, bundle.trim()).await;
    if !device.booted {
        let _ = simctl(&["shutdown", &device.udid]).await;
    }
    shot
}

async fn shoot(udid: &str, app: &Path, bundle: &str) -> Option<Vec<u8>> {
    simctl(&["bootstatus", udid, "-b"]).await?;
    simctl(&["install", udid, &app.to_string_lossy()]).await?;
    simctl(&["launch", "--terminate-running-process", udid, bundle]).await?;
    tokio::time::sleep(SETTLE).await;
    let png = std::env::temp_dir().join(format!("cox-sim-{}-{udid}.png", std::process::id()));
    let taken = simctl(&["io", udid, "screenshot", &png.to_string_lossy()]).await;
    let bytes = taken.and_then(|_| std::fs::read(&png).ok());
    let _ = std::fs::remove_file(&png);
    let _ = simctl(&["terminate", udid, bundle]).await;
    bytes.filter(|b| !b.is_empty())
}

#[cfg(test)]
#[allow(clippy::expect_used)]
mod tests {
    use super::*;

    #[test]
    fn the_app_is_found_and_the_ui_test_runner_is_not_mistaken_for_it() {
        let dd = tempfile::tempdir().expect("tmp");
        let products = dd.path().join("Build/Products/Debug-iphonesimulator");
        for d in ["AppUITests-Runner.app", "Lib.framework"] {
            std::fs::create_dir_all(products.join(d)).expect("mkdir");
        }
        assert_eq!(built_app(dd.path()), None);
        std::fs::create_dir(products.join("App.app")).expect("mkdir");
        assert_eq!(built_app(dd.path()), Some(products.join("App.app")));
    }

    #[tokio::test]
    async fn a_repo_without_an_ios_app_captures_nothing() {
        let ws = tempfile::tempdir().expect("tmp");
        assert!(capture_ios_app(ws.path()).await.is_none());
    }

    /// `MOBILE_REPO=<checkout> SHOT_OUT=<png>`, run with `--ignored`.
    #[tokio::test]
    #[ignore = "builds and runs a real app on a simulator"]
    async fn real_app() {
        let repo = PathBuf::from(std::env::var("MOBILE_REPO").expect("MOBILE_REPO"));
        let png = capture_ios_app(&repo).await.expect("a screenshot");
        std::fs::write(std::env::var("SHOT_OUT").expect("SHOT_OUT"), png).expect("write");
    }
}
