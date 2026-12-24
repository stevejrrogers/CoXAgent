//! Self-heal gives a dirty tree back exactly as it found it, on real git.
#![allow(clippy::unwrap_used)]

use std::fs;
use std::path::Path;

use coxagent_application::ports::outbound::{GitAuthor, GitPort as _};
use coxagent_application::use_cases::run_dev::heal_snapshot::{put_back, take, HealSnapshot};
use coxagent_infrastructure::SystemGit;

fn author() -> GitAuthor {
    GitAuthor {
        name: "bot".into(),
        email: "bot@example.com".into(),
    }
}

/// A repository with three committed files.
async fn repo(dir: &Path) -> SystemGit {
    let git = SystemGit::new();
    assert!(git.raw(dir, &["init", "-q"]).await.0);
    for f in ["edited", "deleted", "same"] {
        fs::write(dir.join(f), "committed").unwrap();
    }
    git.commit_all(dir, "start", &author()).await.unwrap();
    git
}

/// What an engine leaves behind when it fails to repair the build.
fn heal_badly(dir: &Path) {
    for f in ["edited", "deleted", "same", "new", "from-heal"] {
        fs::write(dir.join(f), "healed").unwrap();
    }
}

#[tokio::test]
async fn uncommitted_work_survives_a_heal_that_gives_up() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let git = repo(dir).await;
    fs::write(dir.join("edited"), "mine").unwrap();
    fs::write(dir.join("new"), "mine too").unwrap();
    fs::remove_file(dir.join("deleted")).unwrap();
    let before = git.raw(dir, &["status", "--porcelain"]).await;

    let snapshot = take(&git, dir, &author()).await;
    assert!(matches!(snapshot, HealSnapshot::Kept(_)), "{snapshot:?}");
    heal_badly(dir);
    put_back(&git, dir, &snapshot).await;

    assert_eq!(fs::read_to_string(dir.join("edited")).unwrap(), "mine");
    assert_eq!(fs::read_to_string(dir.join("new")).unwrap(), "mine too");
    assert_eq!(fs::read_to_string(dir.join("same")).unwrap(), "committed");
    assert!(!dir.join("deleted").exists());
    assert!(!dir.join("from-heal").exists());
    assert_eq!(git.raw(dir, &["status", "--porcelain"]).await, before);
}

#[tokio::test]
async fn nothing_is_discarded_without_a_snapshot() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let git = repo(dir).await;
    fs::write(dir.join("edited"), "mine").unwrap();

    put_back(&git, dir, &HealSnapshot::Missing("index locked".into())).await;
    assert_eq!(fs::read_to_string(dir.join("edited")).unwrap(), "mine");
}

#[tokio::test]
async fn a_clean_tree_goes_back_to_head() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let git = repo(dir).await;

    let snapshot = take(&git, dir, &author()).await;
    assert_eq!(snapshot, HealSnapshot::Clean);
    heal_badly(dir);
    put_back(&git, dir, &snapshot).await;
    assert_eq!(git.raw(dir, &["status", "--porcelain"]).await.1.trim(), "");
}
