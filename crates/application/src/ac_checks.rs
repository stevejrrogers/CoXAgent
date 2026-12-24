//! Executable acceptance criteria (SPEC Phase F3): an AC that carries a
//! `check:` command is verified by RUNNING it, not by judgement. Replacing
//! judgement with evidence is how the swarm beats a single strong session —
//! the reviewer can be fooled by a plausible diff; a command cannot.
//!
//! Convention, chosen to survive LLM authorship: anywhere inside the AC
//! line, a backtick-fenced `` `check: <cmd>` `` — or the whole line
//! prefixed `check:`. Checks run in the SAME confinement and worktree as
//! the pre-merge test suite; they add no privilege the dev engine lacks.

/// `(index, command)` for every AC carrying an executable check.
#[must_use]
pub fn extract_checks(acceptance: &[String]) -> Vec<(usize, String)> {
    let mut out = Vec::new();
    for (i, ac) in acceptance.iter().enumerate() {
        let t = ac.trim();
        if let Some(rest) = t.strip_prefix("check:") {
            let cmd = rest.trim();
            if !cmd.is_empty() {
                out.push((i, cmd.to_owned()));
            }
            continue;
        }
        // Backtick form: the FIRST fenced `check: …` in the line.
        let mut s = t;
        while let Some(start) = s.find("`check:") {
            let after = &s[start + 1..];
            if let Some(end) = after.find('`') {
                let cmd = after[..end].trim_start_matches("check:").trim();
                if !cmd.is_empty() {
                    out.push((i, cmd.to_owned()));
                }
                s = &after[end + 1..];
            } else {
                break;
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_forms_extract_and_plain_acs_do_not() {
        let acs = vec![
            "Build stays green — `check: cargo build -q`".to_owned(),
            "check: ./scripts/smoke.sh".to_owned(),
            "A human-judged criterion with no command".to_owned(),
            "Two in one line `check: a` then `check: b`".to_owned(),
        ];
        let got = extract_checks(&acs);
        assert_eq!(
            got,
            vec![
                (0, "cargo build -q".to_owned()),
                (1, "./scripts/smoke.sh".to_owned()),
                (3, "a".to_owned()),
                (3, "b".to_owned()),
            ]
        );
    }

    #[test]
    fn empty_and_malformed_checks_are_ignored() {
        let acs = vec!["check:   ".to_owned(), "`check: unclosed".to_owned()];
        assert!(extract_checks(&acs).is_empty());
    }
}
