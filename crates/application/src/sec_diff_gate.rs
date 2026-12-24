//! SEC-diff gate (SPEC §5 Phase A1): a PR that CLAIMS to fix a security
//! finding must actually touch the flagged surface. The audit trail broke
//! exactly here — SEC PRs #892/#893 merged with ZERO files changed and #895
//! carried unrelated UI work, so "fixed" security findings could be fiction.
//!
//! Pure decision over (ticket text, diff): no IO, fixture-testable with the
//! real incidents. Conservative by design — it refuses only the two shapes
//! that actually happened (empty diff; a diff that misses every path the
//! finding names). A SEC ticket that names no paths only gets the empty-diff
//! rule, so a legitimately broad fix is never blocked on a guess.

/// Whether this ticket id / PR title claims security work.
#[must_use]
pub fn is_sec_claim(ticket_id: Option<&str>, pr_title: &str) -> bool {
    ticket_id.is_some_and(|t| t.starts_with("SEC-"))
        || pr_title.contains("SEC-")
        || pr_title.to_ascii_lowercase().starts_with("fix(sec")
}

/// Path-like tokens the finding names: anything with a directory separator
/// or a source-file extension. These are what a real fix must touch.
fn path_tokens(ticket_text: &str) -> Vec<String> {
    ticket_text
        .split(|c: char| c.is_whitespace() || "`'\"()[]{}<>,;".contains(c))
        .filter(|w| {
            let w = w.trim_matches(|c: char| c == ':' || c == '.');
            w.contains('/')
                || [
                    ".rs", ".py", ".js", ".ts", ".yml", ".yaml", ".toml", ".json", ".sh",
                ]
                .iter()
                .any(|ext| w.ends_with(ext))
        })
        .map(|w| w.trim_matches(|c: char| c == ':' || c == ',').to_owned())
        .filter(|w| w.len() > 3)
        .collect()
}

/// `Some(reason)` when the SEC claim and the diff do not match — the review
/// must answer request-changes with that reason instead of judging the code.
#[must_use]
pub fn sec_diff_refusal(ticket_text: &str, diff: &str) -> Option<String> {
    let changed_anything = diff.lines().any(|l| l.starts_with("diff --git"));
    if !changed_anything {
        return Some(
            "SEC claim with an EMPTY diff — a security fix that changes no file \
             fixes nothing; the finding would read as resolved while still live \
             (this exact shape merged as #892/#893)"
                .to_owned(),
        );
    }
    let flagged = path_tokens(ticket_text);
    if flagged.is_empty() {
        return None; // nothing concrete to cross-check; empty-diff rule only
    }
    let touches_flagged = flagged.iter().any(|p| diff.contains(p.as_str()));
    if touches_flagged {
        return None;
    }
    Some(format!(
        "SEC claim whose diff touches NONE of the paths the finding names \
         ({}) — unrelated work under a security label makes the audit trail \
         lie (the #895 shape); relabel the PR or fix the flagged surface",
        flagged
            .iter()
            .take(4)
            .cloned()
            .collect::<Vec<_>>()
            .join(", ")
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    const TICKET: &str = "Leaked credential: hard-coded Postgres password in \
                          .cox-watchdog/state.py and .cox-watchdog/monitor.py — move to env vars.";

    #[test]
    fn an_empty_diff_under_a_sec_label_is_refused() {
        // The #892/#893 incident: zero files changed, merged as a SEC fix.
        let r = sec_diff_refusal(TICKET, "");
        assert!(r.is_some_and(|m| m.contains("EMPTY diff")));
    }

    #[test]
    fn a_diff_missing_every_flagged_path_is_refused() {
        // The #895 shape: an e2e spec change shipped under a SEC title.
        let diff = "diff --git a/e2e/specs/chat.spec.ts b/e2e/specs/chat.spec.ts\n+++ b/e2e/specs/chat.spec.ts\n+test";
        let r = sec_diff_refusal(TICKET, diff);
        assert!(r.is_some_and(|m| m.contains("NONE of the paths")));
    }

    #[test]
    fn a_real_fix_touching_a_flagged_path_passes() {
        let diff = "diff --git a/.cox-watchdog/state.py b/.cox-watchdog/state.py\n-password='x'\n+password=os.environ['PG_PASSWORD']";
        assert_eq!(sec_diff_refusal(TICKET, diff), None);
    }

    #[test]
    fn a_pathless_finding_only_gets_the_empty_diff_rule() {
        let t = "Harden session cookie flags across the dashboard";
        assert_eq!(
            sec_diff_refusal(
                t,
                "diff --git a/crates/presentation/src/server/auth.rs b/x\n+same_site"
            ),
            None
        );
        assert!(sec_diff_refusal(t, "").is_some());
    }

    #[test]
    fn claims_are_recognised_by_ticket_id_and_title() {
        assert!(is_sec_claim(Some("SEC-DE3FC7"), "whatever"));
        assert!(is_sec_claim(None, "fix(SEC-1234): remove leaked key"));
        assert!(!is_sec_claim(Some("COX-F206"), "feat: delivery integrity"));
    }
}
