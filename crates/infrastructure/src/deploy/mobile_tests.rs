//! Test detection for iOS and Android repositories (SPEC Phase E2).
//!
//! Consulted only when no other toolchain claims the repo root, so a React
//! Native project keeps its `npm test`. Looks at the root plus the `ios/` and
//! `android/` directories.
//!
//! A step is emitted only when this host can run it. A suite that is red
//! because the machine has no simulator or SDK would block every merge for a
//! reason no code change can fix, so such steps are dropped with a warning.

use std::path::{Path, PathBuf};

/// One test command, run from the repository root.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TestStep {
    pub cmd: String,
    pub args: Vec<String>,
}

impl TestStep {
    fn new(cmd: &str, args: &[&str]) -> Self {
        Self {
            cmd: cmd.to_owned(),
            args: args.iter().map(|a| (*a).to_owned()).collect(),
        }
    }
}

/// What this machine offers for mobile test runs.
#[derive(Debug, Clone, Default)]
pub struct MobileHost {
    /// UDID of an available iPhone simulator.
    pub simulator_udid: Option<String>,
    pub android_sdk: Option<PathBuf>,
    pub swift: bool,
}

impl MobileHost {
    pub async fn probe() -> Self {
        let simulators = output_of("xcrun", &["simctl", "list", "devices", "available"]).await;
        Self {
            simulator_udid: simulators.as_deref().and_then(pick_iphone),
            android_sdk: android_sdk(),
            swift: output_of("swift", &["--version"]).await.is_some(),
        }
    }
}

async fn output_of(cmd: &str, args: &[&str]) -> Option<String> {
    let out = tokio::process::Command::new(cmd)
        .args(args)
        .stdin(std::process::Stdio::null())
        .output()
        .await
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

fn android_sdk() -> Option<PathBuf> {
    let from_env = ["ANDROID_HOME", "ANDROID_SDK_ROOT"]
        .iter()
        .filter_map(std::env::var_os)
        .map(PathBuf::from);
    let defaults = std::env::var_os("HOME")
        .map(PathBuf::from)
        .map(|h| [h.join("Library/Android/sdk"), h.join("Android/Sdk")]);
    from_env
        .chain(defaults.into_iter().flatten())
        .find(|p| p.is_dir())
}

/// The iPhone to test on from `simctl list devices available`: a booted one
/// when there is one (no boot wait), else the last listed, which is the newest
/// runtime.
fn pick_iphone(listing: &str) -> Option<String> {
    let phones: Vec<&str> = listing
        .lines()
        .filter(|l| l.trim_start().starts_with("iPhone"))
        .collect();
    let line = phones
        .iter()
        .find(|l| l.contains("(Booted)"))
        .or_else(|| phones.last())?;
    line.split(['(', ')'])
        .find(|s| s.len() == 36 && s.chars().all(|c| c.is_ascii_hexdigit() || c == '-'))
        .map(str::to_owned)
}

fn entries_with_ext(dir: &Path, ext: &str) -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == ext))
        .collect();
    found.sort();
    found
}

/// First shared scheme that has tests. `xcodebuild test` errors out on a
/// scheme without them, which would read as a red suite.
fn testable_scheme(container: &Path) -> Option<String> {
    entries_with_ext(&container.join("xcshareddata/xcschemes"), "xcscheme")
        .into_iter()
        .find(|p| {
            std::fs::read_to_string(p)
                .is_ok_and(|x| x.contains("<TestableReference") || x.contains("<TestPlanReference"))
        })
        .and_then(|p| Some(p.file_stem()?.to_string_lossy().into_owned()))
}

fn is_ios_project(project: &Path) -> bool {
    std::fs::read_to_string(project.join("project.pbxproj"))
        .is_ok_and(|p| p.contains("iphoneos") || p.contains("IPHONEOS_DEPLOYMENT_TARGET"))
}

fn xcode_step(root: &Path, dir: &Path, host: &MobileHost) -> Option<TestStep> {
    let projects = entries_with_ext(dir, "xcodeproj");
    let workspaces = entries_with_ext(dir, "xcworkspace");
    let scheme = workspaces
        .iter()
        .chain(&projects)
        .find_map(|c| testable_scheme(c))?;
    let (flag, container) = workspaces
        .first()
        .map(|w| ("-workspace", w))
        .or_else(|| projects.first().map(|p| ("-project", p)))?;
    let destination = if projects.iter().any(|p| is_ios_project(p)) {
        let Some(udid) = &host.simulator_udid else {
            tracing::warn!("iOS tests skipped: no iPhone simulator on this host");
            return None;
        };
        format!("platform=iOS Simulator,id={udid}")
    } else {
        "platform=macOS".to_owned()
    };
    let container = container.strip_prefix(root).unwrap_or(container);
    Some(TestStep::new(
        "xcodebuild",
        &[
            "test",
            "-quiet",
            flag,
            &container.to_string_lossy(),
            "-scheme",
            &scheme,
            "-destination",
            &destination,
            "CODE_SIGNING_ALLOWED=NO",
        ],
    ))
}

/// `swift test` builds for the host, so a package that declares iOS without
/// macOS cannot be tested that way.
fn swift_package_step(root: &Path, dir: &Path, host: &MobileHost) -> Option<TestStep> {
    let manifest = std::fs::read_to_string(dir.join("Package.swift")).ok()?;
    let ios_only = manifest.contains(".iOS(") && !manifest.contains(".macOS(");
    if !host.swift || ios_only || !manifest.contains(".testTarget(") {
        return None;
    }
    let dir = relative(root, dir);
    Some(TestStep::new("swift", &["test", "--package-path", &dir]))
}

/// JVM unit tests. Instrumented tests need a running emulator; a ticket asks
/// for those with an explicit `check:` criterion.
fn gradle_step(root: &Path, dir: &Path, host: &MobileHost) -> Option<TestStep> {
    if !dir.join("gradlew").is_file() {
        return None;
    }
    let rel = relative(root, dir);
    let wrapper = format!("{rel}/gradlew");
    let gradle = ["sh", &wrapper, "-p", &rel, "test", "--console=plain", "-q"];
    if !is_android(dir) {
        return Some(TestStep::new(gradle[0], &gradle[1..]));
    }
    let Some(sdk) = &host.android_sdk else {
        tracing::warn!("Android tests skipped: no Android SDK on this host");
        return None;
    };
    // `local.properties` is gitignored, so a fresh worktree only learns where
    // the SDK is from the environment.
    let sdk = format!("ANDROID_HOME={}", sdk.display());
    let mut args = vec![sdk.as_str()];
    args.extend(gradle);
    Some(TestStep::new("env", &args))
}

fn is_android(dir: &Path) -> bool {
    [
        "build.gradle",
        "build.gradle.kts",
        "app/build.gradle",
        "app/build.gradle.kts",
        "gradle/libs.versions.toml",
    ]
    .iter()
    .any(|f| std::fs::read_to_string(dir.join(f)).is_ok_and(|t| t.contains("com.android")))
}

fn relative(root: &Path, dir: &Path) -> String {
    match dir.strip_prefix(root) {
        Ok(r) if !r.as_os_str().is_empty() => r.to_string_lossy().into_owned(),
        _ => ".".to_owned(),
    }
}

/// Whether the tree has anything for [`mobile_test_steps`] to look at. Lets
/// callers skip probing the host for repos that are not mobile.
#[must_use]
pub fn looks_mobile(root: &Path) -> bool {
    [root.to_path_buf(), root.join("ios"), root.join("android")]
        .iter()
        .any(|d| {
            d.join("gradlew").is_file()
                || d.join("Package.swift").is_file()
                || !entries_with_ext(d, "xcodeproj").is_empty()
                || !entries_with_ext(d, "xcworkspace").is_empty()
        })
}

/// Every mobile suite in the repo that `host` can run.
#[must_use]
pub fn mobile_test_steps(root: &Path, host: &MobileHost) -> Vec<TestStep> {
    let apple = [root.to_path_buf(), root.join("ios")]
        .into_iter()
        .find_map(|d| xcode_step(root, &d, host).or_else(|| swift_package_step(root, &d, host)));
    let android = [root.to_path_buf(), root.join("android")]
        .into_iter()
        .find_map(|d| gradle_step(root, &d, host));
    apple.into_iter().chain(android).collect()
}

#[cfg(test)]
#[allow(clippy::expect_used)]
mod tests {
    use super::*;

    fn host() -> MobileHost {
        MobileHost {
            simulator_udid: Some("SIM".to_owned()),
            android_sdk: Some(PathBuf::from("/sdk")),
            swift: true,
        }
    }

    fn write(root: &Path, path: &str, text: &str) {
        let p = root.join(path);
        std::fs::create_dir_all(p.parent().expect("parent")).expect("mkdir");
        std::fs::write(p, text).expect("write");
    }

    fn ios_app(root: &Path, dir: &str, scheme: &str) {
        write(
            root,
            &format!("{dir}App.xcodeproj/project.pbxproj"),
            "SDKROOT = iphoneos;",
        );
        write(
            root,
            &format!("{dir}App.xcodeproj/xcshareddata/xcschemes/App.xcscheme"),
            scheme,
        );
    }

    #[test]
    fn an_ios_app_tests_its_scheme_on_the_simulator() {
        let ws = tempfile::tempdir().expect("tmp");
        ios_app(ws.path(), "ios/", "<TestableReference/>");
        let steps = mobile_test_steps(ws.path(), &host());
        assert_eq!(steps.len(), 1);
        assert_eq!(steps[0].cmd, "xcodebuild");
        let line = steps[0].args.join(" ");
        assert!(
            line.contains("-project ios/App.xcodeproj -scheme App"),
            "{line}"
        );
        assert!(line.contains("platform=iOS Simulator,id=SIM"), "{line}");
    }

    #[test]
    fn a_scheme_without_tests_or_a_host_without_simulator_is_not_a_red_suite() {
        let ws = tempfile::tempdir().expect("tmp");
        ios_app(ws.path(), "", "<BuildAction/>");
        assert!(mobile_test_steps(ws.path(), &host()).is_empty());

        let ws = tempfile::tempdir().expect("tmp");
        ios_app(ws.path(), "", "<TestableReference/>");
        assert!(mobile_test_steps(ws.path(), &MobileHost::default()).is_empty());
    }

    #[test]
    fn an_android_app_gets_the_sdk_and_needs_one() {
        let ws = tempfile::tempdir().expect("tmp");
        write(ws.path(), "android/gradlew", "");
        write(
            ws.path(),
            "android/app/build.gradle.kts",
            "id(\"com.android.application\")",
        );
        let steps = mobile_test_steps(ws.path(), &host());
        assert_eq!(steps[0].cmd, "env");
        assert_eq!(
            steps[0].args[..5],
            [
                "ANDROID_HOME=/sdk",
                "sh",
                "android/gradlew",
                "-p",
                "android"
            ]
        );
        assert!(mobile_test_steps(ws.path(), &MobileHost::default()).is_empty());
    }

    #[test]
    fn a_repo_with_both_apps_runs_both_suites() {
        let ws = tempfile::tempdir().expect("tmp");
        ios_app(ws.path(), "ios/", "<TestableReference/>");
        write(ws.path(), "android/gradlew", "");
        write(ws.path(), "android/build.gradle", "com.android.tools.build");
        assert_eq!(mobile_test_steps(ws.path(), &host()).len(), 2);
    }

    #[test]
    fn an_ios_only_swift_package_is_not_run_on_the_mac() {
        let ws = tempfile::tempdir().expect("tmp");
        write(
            ws.path(),
            "Package.swift",
            "platforms: [.iOS(.v17)] .testTarget(",
        );
        assert!(mobile_test_steps(ws.path(), &host()).is_empty());
        write(ws.path(), "Package.swift", ".testTarget(");
        assert_eq!(mobile_test_steps(ws.path(), &host())[0].cmd, "swift");
    }

    #[test]
    fn a_booted_iphone_wins_over_a_newer_one_that_is_off() {
        let a = "66B69243-08D4-46F9-8A5D-A07647B2D99E";
        let b = "137BFFEC-833D-4D0C-A3B1-48B7805A455B";
        let off = format!("-- iOS 26.5 --\n    iPhone 17 ({a}) (Shutdown) \n    iPhone Air ({b}) (Shutdown) \n    iPad Pro 11-inch (M5) (x) (Booted)");
        assert_eq!(pick_iphone(&off).as_deref(), Some(b));
        let on = off.replacen("(Shutdown)", "(Booted)", 1);
        assert_eq!(pick_iphone(&on).as_deref(), Some(a));
        assert_eq!(pick_iphone("== Devices =="), None);
    }

    /// Prints what would run for a real checkout:
    /// `MOBILE_REPO=<path> cargo test -p coxagent-infrastructure --lib real_checkout -- --ignored --nocapture`
    #[tokio::test]
    #[ignore = "inspects a checkout named by MOBILE_REPO"]
    async fn real_checkout() {
        let root = PathBuf::from(std::env::var("MOBILE_REPO").expect("MOBILE_REPO"));
        let host = MobileHost::probe().await;
        println!("{host:?}\n{:#?}", mobile_test_steps(&root, &host));
    }
}
