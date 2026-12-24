//! Reading Xcode projects and simulator listings: which container to pass to
//! `xcodebuild`, which scheme, which iPhone.

use std::path::{Path, PathBuf};

/// An iPhone simulator.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Iphone {
    pub udid: String,
    pub booted: bool,
}

/// The iPhones in `simctl list devices available`, oldest runtime first.
#[must_use]
pub fn iphones(listing: &str) -> Vec<Iphone> {
    listing
        .lines()
        .filter(|l| l.trim_start().starts_with("iPhone"))
        .filter_map(|l| {
            let udid = l
                .split(['(', ')'])
                .find(|s| s.len() == 36 && s.chars().all(|c| c.is_ascii_hexdigit() || c == '-'))?;
            Some(Iphone {
                udid: udid.to_owned(),
                booted: l.contains("(Booted)"),
            })
        })
        .collect()
}

pub(super) fn entries_with_ext(dir: &Path, ext: &str) -> Vec<PathBuf> {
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

/// The Xcode project or workspace of one directory.
#[derive(Debug, Clone)]
pub struct XcodeProject {
    /// `-workspace` or `-project`.
    pub flag: &'static str,
    /// Path of the container, relative to the repository root.
    pub container: String,
    pub is_ios: bool,
    /// Shared scheme files.
    schemes: Vec<PathBuf>,
}

impl XcodeProject {
    /// `None` when `dir` has no project, or one that cannot build here because
    /// its CocoaPods are not installed.
    #[must_use]
    pub fn in_dir(root: &Path, dir: &Path) -> Option<Self> {
        let projects = entries_with_ext(dir, "xcodeproj");
        let workspaces = entries_with_ext(dir, "xcworkspace");
        let (flag, container) = workspaces
            .first()
            .map(|w| ("-workspace", w))
            .or_else(|| projects.first().map(|p| ("-project", p)))?;
        if dir.join("Podfile").is_file() && !dir.join("Pods").is_dir() {
            tracing::warn!("Xcode project skipped: CocoaPods are not installed in this tree");
            return None;
        }
        let container = container.strip_prefix(root).unwrap_or(container);
        Some(Self {
            flag,
            container: container.to_string_lossy().into_owned(),
            is_ios: projects.iter().any(|p| is_ios_project(p)),
            schemes: workspaces
                .iter()
                .chain(&projects)
                .flat_map(|c| entries_with_ext(&c.join("xcshareddata/xcschemes"), "xcscheme"))
                .collect(),
        })
    }

    /// First shared scheme that has tests. `xcodebuild test` errors out on a
    /// scheme without them, which would read as a red suite.
    #[must_use]
    pub fn testable_scheme(&self) -> Option<String> {
        self.scheme_containing(&["<TestableReference", "<TestPlanReference"])
    }

    /// First shared scheme that launches an app.
    #[must_use]
    pub fn runnable_scheme(&self) -> Option<String> {
        self.scheme_containing(&["<BuildableProductRunnable"])
    }

    fn scheme_containing(&self, markers: &[&str]) -> Option<String> {
        self.schemes
            .iter()
            .find(|p| {
                std::fs::read_to_string(p).is_ok_and(|x| markers.iter().any(|m| x.contains(m)))
            })
            .and_then(|p| Some(p.file_stem()?.to_string_lossy().into_owned()))
    }
}

fn is_ios_project(project: &Path) -> bool {
    std::fs::read_to_string(project.join("project.pbxproj"))
        .is_ok_and(|p| p.contains("iphoneos") || p.contains("IPHONEOS_DEPLOYMENT_TARGET"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn iphones_are_listed_with_their_state_and_other_devices_are_not() {
        let a = "66B69243-08D4-46F9-8A5D-A07647B2D99E";
        let b = "137BFFEC-833D-4D0C-A3B1-48B7805A455B";
        let listing = format!(
            "-- iOS 26.5 --\n    iPhone 17 ({a}) (Shutdown) \n    iPhone SE (3rd generation) ({b}) (Booted) \n    iPad Pro 11-inch (M5) ({a}) (Booted)"
        );
        let got: Vec<(String, bool)> = iphones(&listing)
            .into_iter()
            .map(|p| (p.udid, p.booted))
            .collect();
        assert_eq!(got, [(a.to_owned(), false), (b.to_owned(), true)]);
    }
}
