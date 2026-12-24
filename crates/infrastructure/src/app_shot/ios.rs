//! iOS half of the app shot, on a simulator.
//!
//! The simulator lives in a device set of our own, so it neither shows up in
//! nor collides with the ones people and other tools use on this machine.

use super::{
    first_real_frame, flutter_app, is_flutter_repo, run, run_text, BUILD_TIMEOUT, SETTLE,
    STEP_TIMEOUT,
};
use crate::deploy::xcode_project::{iphones, XcodeProject};
use std::hash::{Hash as _, Hasher as _};
use std::path::{Path, PathBuf};

async fn simctl(args: &[&str]) -> Option<String> {
    let set = std::env::temp_dir().join("cox-simulators");
    std::fs::create_dir_all(&set).ok()?;
    let set = set.to_string_lossy();
    let mut full = vec!["simctl", "--set", &set];
    full.extend(args);
    run_text(Path::new("/"), "xcrun", &full, STEP_TIMEOUT).await
}

/// UDID of our simulator, created on first use as the newest iPhone.
async fn simulator() -> Option<String> {
    let devices = simctl(&["list", "devices", "available"]).await?;
    if let Some(phone) = iphones(&devices).pop() {
        return Some(phone.udid);
    }
    let types = simctl(&["list", "devicetypes"]).await?;
    let newest = newest_iphone_type(&types)?;
    simctl(&["create", "iPhone", newest]).await
}

/// The listing starts with the newest models. Only numbered ones count, which
/// leaves out foldables and other unusual screens.
fn newest_iphone_type(listing: &str) -> Option<&str> {
    listing
        .lines()
        .find(|l| {
            l.trim_start()
                .strip_prefix("iPhone ")
                .is_some_and(|m| m.starts_with(|c: char| c.is_ascii_digit()))
        })?
        .split(['(', ')'])
        .find(|p| p.starts_with("com.apple."))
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

pub(super) async fn capture(work_dir: &Path) -> Option<Vec<u8>> {
    let project = if is_flutter_repo(work_dir) {
        Project::Flutter(flutter_app(work_dir, "ios")?)
    } else {
        Project::xcode(work_dir)?
    };
    let udid = simulator().await?;

    let _slot = crate::proc::heavy_slot().await;
    let app = project.build().await?;
    let info = app.join("Info.plist");
    let bundle = run_text(
        work_dir,
        "plutil",
        &[
            "-extract",
            "CFBundleIdentifier",
            "raw",
            &info.to_string_lossy(),
        ],
        STEP_TIMEOUT,
    )
    .await?;

    let shot = shoot(&udid, &app, &bundle).await;
    let _ = simctl(&["shutdown", &udid]).await;
    shot
}

enum Project {
    Xcode {
        root: PathBuf,
        project: XcodeProject,
        scheme: String,
    },
    Flutter(PathBuf),
}

impl Project {
    fn xcode(root: &Path) -> Option<Self> {
        let project = [root.to_path_buf(), root.join("ios")]
            .iter()
            .find_map(|d| XcodeProject::in_dir(root, d))
            .filter(|p| p.is_ios)?;
        Some(Self::Xcode {
            root: root.to_path_buf(),
            scheme: project.runnable_scheme()?,
            project,
        })
    }

    /// Build for any simulator; returns the `.app`.
    async fn build(&self) -> Option<PathBuf> {
        match self {
            Self::Flutter(dir) => {
                let args = ["build", "ios", "--simulator", "--debug"];
                run(dir, "flutter", &args, BUILD_TIMEOUT).await?;
                Some(dir.join("build/ios/iphonesimulator/Runner.app")).filter(|a| a.is_dir())
            }
            Self::Xcode {
                root,
                project,
                scheme,
            } => {
                // One per project, kept between runs so builds stay
                // incremental, and outside the repository so it can never be
                // committed.
                let mut id = std::collections::hash_map::DefaultHasher::new();
                root.hash(&mut id);
                let derived =
                    std::env::temp_dir().join(format!("cox-ios-derived-{:x}", id.finish()));
                let args = [
                    "build",
                    "-quiet",
                    project.flag,
                    &project.container,
                    "-scheme",
                    scheme,
                    "-destination",
                    "generic/platform=iOS Simulator",
                    "-derivedDataPath",
                    &derived.to_string_lossy(),
                    "CODE_SIGNING_ALLOWED=NO",
                ];
                run(root, "xcodebuild", &args, BUILD_TIMEOUT).await?;
                built_app(&derived)
            }
        }
    }
}

async fn shoot(udid: &str, app: &Path, bundle: &str) -> Option<Vec<u8>> {
    simctl(&["bootstatus", udid, "-b"]).await?;
    simctl(&["install", udid, &app.to_string_lossy()]).await?;
    simctl(&["launch", "--terminate-running-process", udid, bundle]).await?;
    let png = std::env::temp_dir().join(format!("cox-sim-{}-{udid}.png", std::process::id()));
    let path = png.to_string_lossy().into_owned();
    let shot = first_real_frame(SETTLE, || async {
        simctl(&["io", udid, "screenshot", &path]).await?;
        std::fs::read(&png).ok()
    })
    .await;
    let _ = std::fs::remove_file(&png);
    let _ = simctl(&["terminate", udid, bundle]).await;
    shot
}

#[cfg(test)]
#[allow(clippy::expect_used)]
mod tests {
    use super::*;

    #[test]
    fn the_newest_numbered_iphone_is_used() {
        let listing = "== Device Types ==\n\
                       iPhone Duo (com.apple.X.iPhone-Duo)\n\
                       iPhone 18 Pro (com.apple.X.iPhone-18-Pro)\n\
                       iPhone 17 (com.apple.X.iPhone-17)";
        assert_eq!(
            newest_iphone_type(listing),
            Some("com.apple.X.iPhone-18-Pro")
        );
        assert_eq!(newest_iphone_type(""), None);
    }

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
}
