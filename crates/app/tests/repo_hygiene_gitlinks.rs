//! Repo hygiene: no gitlinks (mode 160000) may ever be tracked.
//!
//! `.coxagent-worktrees/*` is a runtime scratch area, but its nested repos
//! have leaked into main as gitlink entries TWICE (cleaned in 4f601b43, then
//! re-introduced by #738's squash and cleaned again in #761). `.gitignore`
//! cannot stop an entry that is already tracked on a branch and rides back in
//! through a cherry-pick or squash, so this gate fails any tree that tracks a
//! gitlink at all: the project deliberately has no submodules, so every
//! 160000 entry is a leak.

#![allow(clippy::expect_used)]

use std::process::Command;

/// The whole repo's index, one `ls-files --stage` line per entry. The `:/`
/// pathspec matters: `-C crates/app` alone lists only this crate's subtree,
/// which is how root-level gitlink leaks sailed past the first version.
fn full_index() -> String {
    let root = env!("CARGO_MANIFEST_DIR");
    let out = Command::new("git")
        .args(["-C", root, "ls-files", "--stage", "--", ":/"])
        .output()
        .expect("git ls-files runs");
    assert!(out.status.success(), "git ls-files failed");
    String::from_utf8_lossy(&out.stdout).into_owned()
}

#[test]
fn no_gitlinks_are_tracked() {
    let listing = full_index();
    let gitlinks: Vec<&str> = listing
        .lines()
        .filter(|l| l.starts_with("160000 "))
        .collect();
    assert!(
        gitlinks.is_empty(),
        "tracked gitlink(s) found — a nested repo leaked into the index \
         (this repo has no submodules; drop the entry with `git rm --cached`):\n{}",
        gitlinks.join("\n")
    );
}

/// Runtime/build junk may never be TRACKED. `.gitignore` cannot evict an
/// entry that already rides in through a squash or cherry-pick — exactly how
/// `.coxagent-self-upgrade/deployed-sha` returned after its purge (#360) and
/// how 2.7k `target/` files landed once (f1a51c14). Tracked paths are the
/// authority, so the gate checks them, not the working tree.
#[test]
fn no_runtime_junk_is_tracked() {
    const JUNK: &[&str] = &[
        ".coxagent-self-upgrade/",
        ".coxagent-worktrees/",
        ".claude/worktrees/",
        "/target/",
        ".cox-watchdog/",
        // A deployed hub's own state. The repository is public, and session
        // cookies and a chat dump were once tracked here.
        "deploy/data/",
        "deploy/volume/",
        "deploy/store-snapshot.json",
        "deploy/cox-server.bak.",
        "cookie.txt",
        "-cookie",
    ];
    let listing = full_index();
    let offenders: Vec<&str> = listing
        .lines()
        .filter_map(|l| l.split('\t').nth(1))
        .filter(|path| {
            JUNK.iter()
                .any(|j| path.contains(j) || path.starts_with(j.trim_start_matches('/')))
        })
        .collect();
    assert!(
        offenders.is_empty(),
        "runtime/build junk is tracked — per-machine state and build output \
         never belong in the tree (drop with `git rm -r --cached`):\n{}",
        offenders.join("\n")
    );
}
