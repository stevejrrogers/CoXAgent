//! Module-size ratchet: the "~500 lines → split along a seam" law from
//! CLAUDE.md, as a machine gate. Paper law alone produced 37 NEW oversized
//! files in one quarter (shards.rs 1368, global_search.rs 1090, …) — agents
//! follow gates, not prose.
//!
//! Rules, mirroring `hexagonal_gate.rs`:
//! - A production source file over the limit that is NOT grandfathered fails.
//! - The grandfather list (`size_ratchet_grandfather.txt`) may only shrink: a
//!   listed file now at or under the limit must be delisted, so progress
//!   cannot silently regress.

#![allow(clippy::expect_used)]

use std::collections::BTreeSet;
use std::process::Command;

const LIMIT: usize = 500;
const GRANDFATHER: &str = include_str!("size_ratchet_grandfather.txt");

/// Production sources the law covers: crate Rust files and the dashboard's
/// classic scripts, minus tests and vendored bundles.
fn covered_files(repo: &str) -> Vec<String> {
    let out = Command::new("git")
        .args([
            "-C",
            repo,
            "ls-files",
            "--",
            ":/crates/*.rs",
            ":/crates/presentation/src/web/js/*.js",
        ])
        .output()
        .expect("git ls-files runs");
    assert!(out.status.success(), "git ls-files failed");
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter(|p| {
            !(p.contains("/tests/")
                || p.ends_with("_tests.rs")
                || p.contains("cycle_tests")
                || p.ends_with(".min.js")
                || p.contains("mermaid"))
        })
        .map(str::to_owned)
        .collect()
}

#[test]
fn new_files_stay_under_the_limit_and_the_grandfather_list_only_shrinks() {
    let repo = format!("{}/../..", env!("CARGO_MANIFEST_DIR"));
    let grandfathered: BTreeSet<&str> = GRANDFATHER
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .collect();

    let mut oversize_new: Vec<String> = Vec::new();
    let mut healed: Vec<&str> = Vec::new();
    let mut seen: BTreeSet<String> = BTreeSet::new();
    for path in covered_files(&repo) {
        let Ok(text) = std::fs::read_to_string(format!("{repo}/{path}")) else {
            continue; // deleted locally; the committed tree is what matters
        };
        let lines = text.lines().count();
        seen.insert(path.clone());
        let listed = grandfathered.contains(path.as_str());
        if lines > LIMIT && !listed {
            oversize_new.push(format!("{lines:>5} {path}"));
        }
    }
    for g in &grandfathered {
        if seen.contains(*g) {
            let Ok(text) = std::fs::read_to_string(format!("{repo}/{g}")) else {
                continue;
            };
            if text.lines().count() <= LIMIT {
                healed.push(g);
            }
        } else {
            healed.push(g); // deleted or renamed — delist it
        }
    }

    assert!(
        oversize_new.is_empty(),
        "file(s) over {LIMIT} lines that are not grandfathered — split along a \
         real seam and name the new file for what it IS (never add to the \
         grandfather list):\n{}",
        oversize_new.join("\n")
    );
    assert!(
        healed.is_empty(),
        "grandfathered file(s) now at/under {LIMIT} lines (or gone) — remove \
         them from size_ratchet_grandfather.txt so the ratchet can never \
         loosen:\n{}",
        healed.join("\n")
    );
}
