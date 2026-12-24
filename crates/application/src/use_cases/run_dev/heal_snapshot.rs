//! The working tree as it was before a self-heal pass, and the way back to it.
//!
//! Self-heal runs on trees that are already dirty, so the uncommitted work in
//! them belongs to a ticket or to the person whose checkout it is. Giving up
//! used to reset the tree to HEAD, which deleted that work for good.

use std::path::Path;

use crate::ports::outbound::{GitAuthor, GitPort};
use crate::state::now_rfc3339;

/// What the tree held before healing.
#[derive(Debug, PartialEq, Eq)]
pub enum HealSnapshot {
    /// Kept as a commit on this ref.
    Kept(String),
    /// The tree equalled HEAD.
    Clean,
    /// It could not be kept, so nothing in the tree may be discarded.
    Missing(String),
}

/// Keep the tree's uncommitted work on a ref. The tree itself is not changed.
pub async fn take(git: &dyn GitPort, work_dir: &Path, author: &GitAuthor) -> HealSnapshot {
    let ref_name = super::wip::unattributed_wip_ref(work_dir, &now_rfc3339());
    let message = "WIP checkpoint: the tree before a self-heal pass";
    match git
        .checkpoint_tree(work_dir, &ref_name, message, author)
        .await
    {
        Ok(Some(_)) => HealSnapshot::Kept(ref_name),
        Ok(None) => HealSnapshot::Clean,
        Err(e) => HealSnapshot::Missing(e.to_string()),
    }
}

/// Drop what the heal pass changed and bring the earlier work back.
pub async fn put_back(git: &dyn GitPort, work_dir: &Path, snapshot: &HealSnapshot) {
    let tree = match snapshot {
        HealSnapshot::Kept(ref_name) => ref_name.as_str(),
        HealSnapshot::Clean => "HEAD",
        HealSnapshot::Missing(why) => {
            tracing::warn!("DEV self-heal: tree left as it is, no snapshot to return to ({why})");
            return;
        }
    };
    // `read-tree` makes the files match the snapshot, deletions included; the
    // mixed reset then leaves them uncommitted, as they were.
    for args in [
        &["clean", "-fd"][..],
        &["read-tree", "-u", "--reset", tree],
        &["reset", "--quiet"],
    ] {
        if !git.raw(work_dir, args).await.0 {
            tracing::warn!(
                "DEV self-heal: `git {}` failed; the earlier work is on {tree}",
                args.join(" ")
            );
            return;
        }
    }
    tracing::warn!("DEV self-heal: restored the tree from before the heal pass ({tree})");
}
