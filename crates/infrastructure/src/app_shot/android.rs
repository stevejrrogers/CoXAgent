//! Android half of the app shot, on an emulator.
//!
//! The virtual device is our own, kept outside the user's device list. Theirs
//! may have a screen lock, which keeps Android from starting any app.

use super::{
    first_real_frame, flutter_app, is_flutter_repo, run, BUILD_TIMEOUT, SETTLE, STEP_TIMEOUT,
};
use crate::deploy::mobile_tests::{android_sdk, is_android};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// A cold boot takes over a minute on an idle machine.
const BOOT_TIMEOUT: Duration = Duration::from_secs(420);

/// Every step retries, so an overloaded machine needs an end to it.
const SHOOT_TIMEOUT: Duration = Duration::from_secs(600);

struct Apk {
    path: PathBuf,
    package: String,
}

pub(super) async fn capture(work_dir: &Path) -> Option<Vec<u8>> {
    let sdk = android_sdk()?;
    let project = if is_flutter_repo(work_dir) {
        Project::Flutter(flutter_app(work_dir, "android")?)
    } else {
        Project::Gradle(
            [work_dir.to_path_buf(), work_dir.join("android")]
                .into_iter()
                .find(|d| d.join("gradlew").is_file() && is_android(d))?,
        )
    };
    let avd_home = own_avd(&sdk)?;

    let _slot = crate::proc::heavy_slot().await;
    let apk = project.build(&sdk).await?;
    let emulator = Emulator::start(&sdk, &avd_home).await?;
    let shot = tokio::time::timeout(SHOOT_TIMEOUT, emulator.shoot(&apk))
        .await
        .unwrap_or_else(|_| {
            tracing::warn!("app shot: gave up, the emulator is too slow");
            None
        });
    emulator.stop().await;
    shot
}

fn tool(sdk: &Path, path: &str) -> String {
    sdk.join(path).to_string_lossy().into_owned()
}

const AVD: &str = "coxagent";

/// Newest installed system image, as a path relative to the SDK.
fn newest_system_image(sdk: &Path) -> Option<PathBuf> {
    let dirs = |p: PathBuf| -> Vec<PathBuf> {
        std::fs::read_dir(p)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_dir())
            .collect()
    };
    let api = |image: &Path| -> f32 {
        image
            .components()
            .rev()
            .nth(2)
            .and_then(|c| {
                c.as_os_str()
                    .to_str()?
                    .strip_prefix("android-")?
                    .parse()
                    .ok()
            })
            .unwrap_or(0.0)
    };
    // The emulator only runs images of the host's own architecture.
    let abi = if cfg!(target_arch = "aarch64") {
        "arm64-v8a"
    } else {
        "x86_64"
    };
    dirs(sdk.join("system-images"))
        .into_iter()
        .flat_map(dirs)
        // TV, watch and car images are not phones.
        .filter(|tag| {
            tag.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n == "default" || n.starts_with("google_apis"))
        })
        .map(|tag| tag.join(abi))
        .filter(|p| p.is_dir())
        .max_by(|a, b| api(a).total_cmp(&api(b)))
        .and_then(|p| Some(p.strip_prefix(sdk).ok()?.to_path_buf()))
}

/// Define our virtual device, if it is not there yet; returns the directory to
/// use as `ANDROID_AVD_HOME`.
fn own_avd(sdk: &Path) -> Option<PathBuf> {
    let home = std::env::temp_dir().join("cox-avd");
    let ini = home.join(format!("{AVD}.ini"));
    if ini.is_file() {
        return Some(home);
    }
    let Some(image) = newest_system_image(sdk) else {
        tracing::warn!("app shot: no Android system image is installed");
        return None;
    };
    let abi = image.file_name()?.to_str()?;
    let arch = if abi == "x86_64" { "x86_64" } else { "arm64" };
    let dir = home.join(format!("{AVD}.avd"));
    std::fs::create_dir_all(&dir).ok()?;
    let config = format!(
        "abi.type={abi}\nhw.cpu.arch={arch}\nimage.sysdir.1={}/\n\
         disk.dataPartition.size=6G\nhw.ramSize=2048\nhw.keyboard=yes\n\
         hw.lcd.width=1080\nhw.lcd.height=2400\nhw.lcd.density=420\n\
         hw.gpu.enabled=yes\nhw.gpu.mode=auto\n",
        image.display()
    );
    std::fs::write(dir.join("config.ini"), config).ok()?;
    std::fs::write(&ini, format!("path={}\n", dir.display())).ok()?;
    Some(home)
}

enum Project {
    Gradle(PathBuf),
    Flutter(PathBuf),
}

impl Project {
    async fn build(&self, sdk: &Path) -> Option<Apk> {
        let home = format!("ANDROID_HOME={}", sdk.display());
        match self {
            Self::Gradle(dir) => {
                let args = [
                    &home,
                    "sh",
                    "gradlew",
                    "assembleDebug",
                    "-q",
                    "--console=plain",
                ];
                run(dir, "env", &args, BUILD_TIMEOUT).await?;
                let mut modules: Vec<PathBuf> = std::fs::read_dir(dir)
                    .ok()?
                    .flatten()
                    .map(|e| e.path())
                    .collect();
                modules.sort_by_key(|m| (!m.ends_with("app"), m.clone()));
                modules
                    .iter()
                    .find_map(|m| debug_apk(&m.join("build/outputs/apk")))
            }
            Self::Flutter(dir) => {
                let args = [&home, "flutter", "build", "apk", "--debug"];
                run(dir, "env", &args, BUILD_TIMEOUT).await?;
                debug_apk(&dir.join("build/app/outputs/apk"))
            }
        }
    }
}

/// The debug APK under a module's `outputs/apk`, from the metadata Gradle
/// writes next to it.
fn debug_apk(dir: &Path) -> Option<Apk> {
    let metadata = std::fs::read_to_string(dir.join("output-metadata.json"))
        .ok()
        .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok());
    if let Some(m) = metadata {
        let debug = m["variantName"]
            .as_str()
            .is_some_and(|v| v.to_lowercase().ends_with("debug"));
        if debug {
            return Some(Apk {
                path: dir.join(m["elements"][0]["outputFile"].as_str()?),
                package: m["applicationId"].as_str()?.to_owned(),
            });
        }
    }
    let mut subdirs: Vec<PathBuf> = std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir() && !p.ends_with("androidTest"))
        .collect();
    subdirs.sort();
    subdirs.iter().find_map(|d| debug_apk(d))
}

/// Whether `dumpsys window windows` lists a "not responding" dialog about
/// anything but `package`.
fn has_unrelated_anr(windows: &str, package: &str) -> bool {
    windows
        .lines()
        .filter_map(|l| l.split_once("Application Not Responding: "))
        .any(|(_, rest)| !rest.starts_with(package))
}

/// A hub that was killed mid-capture leaves its emulator running, and a virtual
/// device can only run once. Captures are serialized, so any instance of ours
/// is such a leftover.
async fn stop_leftovers(adb: &str) {
    let root = Path::new("/");
    let Some(devices) = run(root, adb, &["devices"], STEP_TIMEOUT).await else {
        return;
    };
    for serial in String::from_utf8_lossy(&devices)
        .lines()
        .filter_map(|l| l.split_whitespace().next())
        .filter(|s| s.starts_with("emulator-"))
    {
        let name = run(
            root,
            adb,
            &["-s", serial, "emu", "avd", "name"],
            STEP_TIMEOUT,
        )
        .await;
        if name.is_some_and(|n| n.split(|b| b"\r\n".contains(b)).next() == Some(AVD.as_bytes())) {
            let _ = run(root, adb, &["-s", serial, "emu", "kill"], STEP_TIMEOUT).await;
            // It releases the device only once it has shut down.
            tokio::time::sleep(Duration::from_secs(10)).await;
        }
    }
}

struct Emulator {
    adb: String,
    serial: String,
    process: tokio::process::Child,
}

impl Emulator {
    async fn start(sdk: &Path, avd_home: &Path) -> Option<Self> {
        let adb = tool(sdk, "platform-tools/adb");
        stop_leftovers(&adb).await;
        // An emulator owns its console port and the next one.
        let port = (5600..5680).step_by(2).find(|p| {
            [*p, p + 1]
                .iter()
                .all(|p| std::net::TcpListener::bind(("127.0.0.1", *p)).is_ok())
        })?;
        // Normal priority, unlike builds: a niced emulator misses its boot
        // deadline while anything is compiling.
        let process = tokio::process::Command::new(tool(sdk, "emulator/emulator"))
            .process_group(0)
            .args(["-avd", AVD, "-port", &port.to_string()])
            .args(["-no-window", "-no-audio", "-no-boot-anim"])
            .args(["-no-snapshot-save", "-gpu", "auto"])
            .env("ANDROID_HOME", sdk)
            .env("ANDROID_AVD_HOME", avd_home)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .ok()?;
        let me = Self {
            adb,
            serial: format!("emulator-{port}"),
            process,
        };
        if tokio::time::timeout(BOOT_TIMEOUT, me.booted())
            .await
            .is_err()
        {
            tracing::warn!("app shot: the emulator did not boot");
            me.stop().await;
            return None;
        }
        Some(me)
    }

    async fn booted(&self) {
        loop {
            // Not through `run`: it fails, and would log, until boot is done.
            let state = tokio::process::Command::new(&self.adb)
                .args(["-s", &self.serial, "shell", "getprop", "sys.boot_completed"])
                .stdin(std::process::Stdio::null())
                .output()
                .await;
            if state.is_ok_and(|o| o.stdout.starts_with(b"1")) {
                return;
            }
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
    }

    async fn adb(&self, args: &[&str]) -> Option<Vec<u8>> {
        let mut full = vec!["-s", &self.serial];
        full.extend(args);
        run(Path::new("/"), &self.adb, &full, STEP_TIMEOUT).await
    }

    async fn shoot(&self, apk: &Apk) -> Option<Vec<u8>> {
        // `-g` grants runtime permissions, so the shot is of the app rather
        // than of a permission dialog.
        let path = apk.path.to_string_lossy();
        self.adb_when_ready(&["install", "-r", "-g", &path]).await?;
        self.adb(&["shell", "svc", "power", "stayon", "true"]).await;
        let launcher = ["-c", "android.intent.category.LAUNCHER", "1"];
        let mut launch = vec!["shell", "monkey", "-p", &apk.package];
        launch.extend(launcher);
        self.adb_when_ready(&launch).await?;
        first_real_frame(SETTLE, || async {
            // The display turns itself off after a minute, and a slow start
            // easily takes longer.
            self.adb(&["shell", "input keyevent WAKEUP; wm dismiss-keyguard"])
                .await;
            self.clear_view(&apk.package).await;
            self.adb(&["exec-out", "screencap", "-p"])
                .await
                .filter(|png| png.starts_with(b"\x89PNG"))
        })
        .await
    }

    /// Wait for the splash screen to go, and close "not responding" dialogs
    /// about other processes: on a busy machine background services time out
    /// and Android's dialog about them covers the app. A dialog about the app
    /// itself is left alone, because that is a finding.
    async fn clear_view(&self, package: &str) {
        for _ in 0..20 {
            let windows = self.adb(&["shell", "dumpsys", "window", "windows"]).await;
            let windows = windows.unwrap_or_default();
            let windows = String::from_utf8_lossy(&windows);
            if has_unrelated_anr(&windows, package) {
                let close = "android.intent.action.CLOSE_SYSTEM_DIALOGS";
                self.adb(&["shell", "am", "broadcast", "-a", close]).await;
            } else if !windows.contains(&format!("Splash Screen {package}")) {
                return;
            }
            tokio::time::sleep(Duration::from_secs(3)).await;
        }
    }

    /// The device drops its connection and rejects installs for a while after
    /// it reports a completed boot, most of all on its first one.
    async fn adb_when_ready(&self, args: &[&str]) -> Option<Vec<u8>> {
        for _ in 0..11 {
            if let Some(out) = self.adb(args).await {
                return Some(out);
            }
            tokio::time::sleep(Duration::from_secs(5)).await;
        }
        self.adb(args).await
    }

    async fn stop(mut self) {
        let _ = self.adb(&["emu", "kill"]).await;
        let exited = tokio::time::timeout(Duration::from_secs(20), self.process.wait()).await;
        if exited.is_err() {
            if let Some(pid) = self.process.id() {
                crate::proc::kill_group(pid);
            }
        }
    }
}

#[cfg(test)]
#[allow(clippy::expect_used)]
mod tests {
    use super::*;

    #[test]
    fn the_newest_phone_image_for_this_machine_is_used() {
        let sdk = tempfile::tempdir().expect("tmp");
        assert_eq!(newest_system_image(sdk.path()), None);
        let abi = if cfg!(target_arch = "aarch64") {
            "arm64-v8a"
        } else {
            "x86_64"
        };
        for image in [
            format!("android-9/google_apis/{abi}"),
            format!("android-37.0/google_apis_playstore/{abi}"),
            format!("android-38/android-wear/{abi}"),
            "android-39/default/riscv64".to_owned(),
        ] {
            std::fs::create_dir_all(sdk.path().join("system-images").join(image)).expect("mkdir");
        }
        let want = format!("system-images/android-37.0/google_apis_playstore/{abi}");
        assert_eq!(newest_system_image(sdk.path()), Some(PathBuf::from(want)));
    }

    #[test]
    fn only_dialogs_about_other_processes_are_closed() {
        let window = |of: &str| {
            format!(
                "  Window #3 Window{{a1 u0 Application Not Responding: {of}}}:\n    mDisplayId=0"
            )
        };
        assert!(has_unrelated_anr(&window("com.android.systemui"), "com.x"));
        assert!(!has_unrelated_anr(&window("com.x"), "com.x"));
        assert!(!has_unrelated_anr(
            "  Window #1 Window{b2 u0 com.x/.Main}:",
            "com.x"
        ));
    }

    #[test]
    fn the_debug_apk_is_found_through_flavors_and_not_the_release_or_test_one() {
        let out = tempfile::tempdir().expect("tmp");
        let write = |dir: &str, variant: &str| {
            let d = out.path().join(dir);
            std::fs::create_dir_all(&d).expect("mkdir");
            let text = format!(
                r#"{{"applicationId":"com.x.{variant}","variantName":"{variant}","elements":[{{"outputFile":"a.apk"}}]}}"#
            );
            std::fs::write(d.join("output-metadata.json"), text).expect("write");
        };
        write("androidTest/debug", "debugAndroidTestDebug");
        write("release", "release");
        assert!(debug_apk(out.path()).is_none());
        write("free/debug", "freeDebug");
        let apk = debug_apk(out.path()).expect("apk");
        assert_eq!(apk.package, "com.x.freeDebug");
        assert_eq!(apk.path, out.path().join("free/debug/a.apk"));
    }
}
