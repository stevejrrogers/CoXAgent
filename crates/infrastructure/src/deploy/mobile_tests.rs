//! Test detection for iOS, Android and Flutter repositories (SPEC Phase E2).
//!
//! Consulted only when no other toolchain claims the repo root, so a React
//! Native project keeps its `npm test`. Looks at the root plus the `ios/` and
//! `android/` directories.
//!
//! A Flutter repo is tested through its Dart packages only. Its `ios/` and
//! `android/` projects depend on generated, gitignored files, so building them
//! directly fails in a fresh worktree.
//!
//! A step is emitted only when this host can run it. A suite that is red
//! because the machine has no simulator or SDK would block every merge for a
//! reason no code change can fix, so such steps are dropped with a warning.

use super::xcode_project::{entries_with_ext, iphones, XcodeProject};
use std::path::{Path, PathBuf};

/// One test command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TestStep {
    /// Where to run it, relative to the repository root.
    pub dir: String,
    pub cmd: String,
    pub args: Vec<String>,
}

impl TestStep {
    fn new(cmd: &str, args: &[&str]) -> Self {
        Self {
            dir: ".".to_owned(),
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
    pub flutter: bool,
    pub dart: bool,
}

impl MobileHost {
    pub async fn probe() -> Self {
        let simulators = output_of("xcrun", &["simctl", "list", "devices", "available"]).await;
        Self {
            simulator_udid: simulators.as_deref().and_then(|l| {
                // A booted one saves the boot wait.
                let phones = iphones(l);
                let pick = phones.iter().find(|p| p.booted).or(phones.last())?;
                Some(pick.udid.clone())
            }),
            android_sdk: android_sdk(),
            swift: output_of("swift", &["--version"]).await.is_some(),
            flutter: on_path("flutter"),
            dart: on_path("dart"),
        }
    }
}

fn on_path(bin: &str) -> bool {
    std::env::var_os("PATH")
        .is_some_and(|paths| std::env::split_paths(&paths).any(|d| d.join(bin).is_file()))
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

pub(crate) fn android_sdk() -> Option<PathBuf> {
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

fn xcode_step(root: &Path, dir: &Path, host: &MobileHost) -> Option<TestStep> {
    let project = XcodeProject::in_dir(root, dir)?;
    let scheme = project.testable_scheme()?;
    let destination = if project.is_ios {
        let Some(udid) = &host.simulator_udid else {
            tracing::warn!("iOS tests skipped: no iPhone simulator on this host");
            return None;
        };
        format!("platform=iOS Simulator,id={udid}")
    } else {
        "platform=macOS".to_owned()
    };
    Some(TestStep::new(
        "xcodebuild",
        &[
            "test",
            "-quiet",
            project.flag,
            &project.container,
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

pub(crate) fn is_android(dir: &Path) -> bool {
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

/// Directories up to two levels deep that hold a `pubspec.yaml`.
pub(crate) fn dart_packages(root: &Path) -> Vec<PathBuf> {
    let subdirs = |dir: &Path| -> Vec<PathBuf> {
        let mut dirs: Vec<PathBuf> = std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .filter(|p| {
                p.is_dir()
                    && p.file_name()
                        .is_some_and(|n| !n.to_string_lossy().starts_with('.') && n != "build")
            })
            .collect();
        dirs.sort();
        dirs
    };
    let children = subdirs(root);
    let grandchildren = children.iter().flat_map(|d| subdirs(d));
    std::iter::once(root.to_path_buf())
        .chain(children.iter().cloned())
        .chain(grandchildren)
        .filter(|d| d.join("pubspec.yaml").is_file())
        .collect()
}

fn has_dart_tests(dir: &Path) -> bool {
    std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .any(|e| {
            let p = e.path();
            p.is_dir() && has_dart_tests(&p) || p.to_string_lossy().ends_with("_test.dart")
        })
}

fn dart_steps(root: &Path, packages: &[PathBuf], host: &MobileHost) -> Vec<TestStep> {
    packages
        .iter()
        .filter(|d| has_dart_tests(&d.join("test")))
        .filter_map(|d| {
            let flutter = std::fs::read_to_string(d.join("pubspec.yaml"))
                .is_ok_and(|y| y.contains("sdk: flutter"));
            let (cmd, installed) = if flutter {
                ("flutter", host.flutter)
            } else {
                ("dart", host.dart)
            };
            let dir = relative(root, d);
            if !installed {
                tracing::warn!("tests in {dir} skipped: no `{cmd}` on this host");
                return None;
            }
            Some(TestStep {
                dir,
                ..TestStep::new(cmd, &["test"])
            })
        })
        .collect()
}

/// Whether the tree has anything for [`mobile_test_steps`] to look at. Lets
/// callers skip probing the host for repos that are not mobile.
#[must_use]
pub fn looks_mobile(root: &Path) -> bool {
    !dart_packages(root).is_empty()
        || [root.to_path_buf(), root.join("ios"), root.join("android")]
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
    let packages = dart_packages(root);
    if !packages.is_empty() {
        return dart_steps(root, &packages, host);
    }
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
            flutter: true,
            dart: true,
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
    fn a_flutter_workspace_tests_its_packages_and_never_the_native_projects() {
        let ws = tempfile::tempdir().expect("tmp");
        let r = ws.path();
        write(r, "pubspec.yaml", "workspace: [app, packages/domain]");
        write(r, "app/pubspec.yaml", "flutter:\n    sdk: flutter");
        write(r, "app/test/ui/home_test.dart", "");
        write(r, "packages/domain/pubspec.yaml", "name: domain");
        write(r, "packages/domain/test/a_test.dart", "");
        write(r, "packages/untested/pubspec.yaml", "name: untested");
        ios_app(r, "ios/", "<TestableReference/>");
        write(r, "android/gradlew", "");
        let got: Vec<(String, String)> = mobile_test_steps(r, &host())
            .into_iter()
            .map(|s| (s.dir, s.cmd))
            .collect();
        assert_eq!(
            got,
            [
                ("app".to_owned(), "flutter".to_owned()),
                ("packages/domain".to_owned(), "dart".to_owned()),
            ]
        );
    }

    #[test]
    fn uninstalled_pods_skip_the_ios_suite() {
        let ws = tempfile::tempdir().expect("tmp");
        ios_app(ws.path(), "", "<TestableReference/>");
        write(ws.path(), "Podfile", "");
        assert!(mobile_test_steps(ws.path(), &host()).is_empty());
        std::fs::create_dir(ws.path().join("Pods")).expect("mkdir");
        assert_eq!(mobile_test_steps(ws.path(), &host()).len(), 1);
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
