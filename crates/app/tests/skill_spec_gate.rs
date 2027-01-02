//! Skill-contract gate (SPEC Phase H1): the only surface in the repo that had a
//! rule ("a SKILL.md must be well-formed") but no machine gate to enforce it —
//! §4 says a law exists only when a gate can fail. Mirrors `size_ratchet.rs` /
//! `hexagonal_gate.rs`: pure scan over committed files, fail with the reason.
//!
//! Format follows the open Agent Skills spec (agentskills.io): a skill is a
//! directory holding `SKILL.md` whose YAML frontmatter carries exactly two
//! required keys — `name` and `description` — plus a small set of optional
//! keys. Rules enforced here, each a thing the spec pins down crisply:
//!   - `name` is required, matches its directory name, is lowercase/hyphen
//!     (no leading/trailing/double hyphen), and is ≤ 64 chars.
//!   - `description` is required, non-empty, and ≤ 1024 chars — it is the whole
//!     routing signal, so an empty or truncated one is a real defect.
//!   - Frontmatter carries only known keys. In particular there is NO top-level
//!     `version` in the spec (version lives under `metadata`); inventing one is
//!     non-conformant, so it fails here.
//!   - `allowed-tools`, if present, is a space-delimited STRING, never a YAML
//!     list (the known cross-implementation interop bug).
//!   - The body (after frontmatter) stays ≤ 500 lines, matching the repo's
//!     module-size discipline and the spec's progressive-disclosure budget.

#![allow(clippy::expect_used)]

use std::process::Command;

/// Body-size budget, in lines, after the frontmatter block.
const BODY_LINE_LIMIT: usize = 500;
/// Spec caps: `name` ≤ 64 chars, `description` ≤ 1024 chars.
const NAME_MAX: usize = 64;
const DESCRIPTION_MAX: usize = 1024;

/// Top-level frontmatter keys the spec allows. Anything else (notably a
/// top-level `version`) is rejected so skills stay conformant.
const KNOWN_KEYS: &[&str] = &[
    "name",
    "description",
    "allowed-tools",
    "metadata",
    "compatibility",
    "license",
];

fn skill_files(repo: &str) -> Vec<String> {
    let out = Command::new("git")
        .args(["-C", repo, "ls-files", "--", ":/.claude/skills/**/SKILL.md"])
        .output()
        .expect("git ls-files runs");
    assert!(out.status.success(), "git ls-files failed");
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(str::to_owned)
        .collect()
}

/// Split a SKILL.md into (frontmatter lines, body line count). Returns `None`
/// when there is no leading `---` frontmatter block at all.
fn split_frontmatter(text: &str) -> Option<(Vec<String>, usize)> {
    let mut lines = text.lines();
    if lines.next()?.trim() != "---" {
        return None;
    }
    let mut fm: Vec<String> = Vec::new();
    for line in lines.by_ref() {
        if line.trim() == "---" {
            let body = lines.count();
            return Some((fm, body));
        }
        fm.push(line.to_owned());
    }
    None // unterminated frontmatter
}

/// The directory name that owns a `.claude/skills/<bundle>/<name>/SKILL.md`
/// (or `.claude/skills/<name>/SKILL.md`) — the component just before SKILL.md.
fn owning_dir(path: &str) -> &str {
    path.trim_end_matches("/SKILL.md")
        .rsplit('/')
        .next()
        .unwrap_or("")
}

fn is_lower_hyphen(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('-')
        && !name.ends_with('-')
        && !name.contains("--")
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

/// Top-level keys in a frontmatter block: lines of the form `key:` at column 0
/// (nested list items / map entries are indented, so they are skipped).
fn top_level_keys(fm: &[String]) -> Vec<String> {
    fm.iter()
        .filter(|l| !l.is_empty() && !l.starts_with(char::is_whitespace) && !l.starts_with('#'))
        .filter_map(|l| l.split_once(':').map(|(k, _)| k.trim().to_owned()))
        .collect()
}

/// The raw value text for a top-level scalar key (`key: value`), if present.
fn scalar_value<'a>(fm: &'a [String], key: &str) -> Option<&'a str> {
    let prefix = format!("{key}:");
    fm.iter()
        .find(|l| l.starts_with(&prefix))
        .map(|l| l[prefix.len()..].trim())
}

/// `allowed-tools` declared as a YAML block list (`allowed-tools:` then indented
/// `- item` lines) rather than the spec's space-delimited string.
fn allowed_tools_is_list(fm: &[String]) -> bool {
    let mut it = fm.iter();
    while let Some(l) = it.next() {
        if l.trim_start() == "allowed-tools:" && !l.starts_with(char::is_whitespace) {
            // key present with empty inline value: a block list follows iff the
            // next non-empty line is an indented `-` item.
            if let Some(next) = it.next() {
                return next.starts_with(char::is_whitespace) && next.trim_start().starts_with('-');
            }
        }
    }
    false
}

#[test]
fn every_skill_md_is_spec_conformant() {
    let repo = format!("{}/../..", env!("CARGO_MANIFEST_DIR"));
    let files = skill_files(&repo);

    let mut failures: Vec<String> = Vec::new();
    for rel in &files {
        let full = format!("{repo}/{rel}");
        let text = std::fs::read_to_string(&full)
            .unwrap_or_else(|e| panic!("read {rel}: {e}"));

        let Some((fm, body_lines)) = split_frontmatter(&text) else {
            failures.push(format!("{rel}: missing or unterminated `---` YAML frontmatter"));
            continue;
        };

        let keys = top_level_keys(&fm);

        // name: required, matches dir, lowercase-hyphen, ≤ NAME_MAX.
        match scalar_value(&fm, "name") {
            None => failures.push(format!("{rel}: frontmatter missing required `name`")),
            Some(name) => {
                let name = name.trim_matches(|c| c == '"' || c == '\'');
                let dir = owning_dir(rel);
                if name != dir {
                    failures.push(format!(
                        "{rel}: `name` is {name:?} but must match its directory {dir:?}"
                    ));
                }
                if name.len() > NAME_MAX {
                    failures.push(format!("{rel}: `name` is {} chars (max {NAME_MAX})", name.len()));
                }
                if !is_lower_hyphen(name) {
                    failures.push(format!(
                        "{rel}: `name` {name:?} must be lowercase letters/digits/hyphens, no leading/trailing/double hyphen"
                    ));
                }
            }
        }

        // description: required, non-empty, ≤ DESCRIPTION_MAX.
        match scalar_value(&fm, "description") {
            None => failures.push(format!("{rel}: frontmatter missing required `description`")),
            Some(desc) => {
                let desc = desc.trim().trim_matches(|c| c == '"' || c == '\'').trim();
                if desc.is_empty() {
                    failures.push(format!("{rel}: `description` is empty (it is the whole routing signal)"));
                } else if desc.len() > DESCRIPTION_MAX {
                    failures.push(format!(
                        "{rel}: `description` is {} chars (max {DESCRIPTION_MAX})",
                        desc.len()
                    ));
                }
            }
        }

        // only known keys; no top-level `version`.
        for k in &keys {
            if k == "version" {
                failures.push(format!(
                    "{rel}: top-level `version` is not in the spec — put it under `metadata.version`"
                ));
            } else if !KNOWN_KEYS.contains(&k.as_str()) {
                failures.push(format!("{rel}: unknown frontmatter key `{k}`"));
            }
        }

        // allowed-tools must be a space-delimited string, not a YAML list.
        if keys.iter().any(|k| k == "allowed-tools") && allowed_tools_is_list(&fm) {
            failures.push(format!(
                "{rel}: `allowed-tools` must be a space-delimited string (e.g. `Bash(git:*) Read`), not a YAML list"
            ));
        }

        // body size budget.
        if body_lines > BODY_LINE_LIMIT {
            failures.push(format!(
                "{rel}: body is {body_lines} lines (max {BODY_LINE_LIMIT}); move detail into referenced files (progressive disclosure)"
            ));
        }
    }

    assert!(
        failures.is_empty(),
        "SKILL.md spec violations ({}):\n{}",
        failures.len(),
        failures.join("\n")
    );
}

#[cfg(test)]
mod unit {
    use super::*;

    #[test]
    fn frontmatter_split_counts_body() {
        let (fm, body) = split_frontmatter("---\nname: x\n---\na\nb\n").expect("has frontmatter");
        assert_eq!(fm, vec!["name: x".to_owned()]);
        assert_eq!(body, 2);
    }

    #[test]
    fn no_frontmatter_is_none() {
        assert!(split_frontmatter("# just a heading\n").is_none());
        assert!(split_frontmatter("---\nname: x\n").is_none(), "unterminated");
    }

    #[test]
    fn owning_dir_is_the_component_before_skill_md() {
        assert_eq!(owning_dir(".claude/skills/gitnexus/gitnexus-cli/SKILL.md"), "gitnexus-cli");
        assert_eq!(owning_dir(".claude/skills/solo/SKILL.md"), "solo");
    }

    #[test]
    fn lower_hyphen_rules() {
        assert!(is_lower_hyphen("gitnexus-cli"));
        assert!(is_lower_hyphen("skill2"));
        assert!(!is_lower_hyphen("Gitnexus"));
        assert!(!is_lower_hyphen("-lead"));
        assert!(!is_lower_hyphen("trail-"));
        assert!(!is_lower_hyphen("double--hyphen"));
        assert!(!is_lower_hyphen("has space"));
    }

    #[test]
    fn detects_allowed_tools_list_vs_string() {
        let list = vec![
            "name: x".to_owned(),
            "allowed-tools:".to_owned(),
            "  - Bash".to_owned(),
        ];
        assert!(allowed_tools_is_list(&list));
        let string = vec!["allowed-tools: Bash(git:*) Read".to_owned()];
        assert!(!allowed_tools_is_list(&string));
    }

    #[test]
    fn top_level_keys_skip_nested_and_comments() {
        let fm = vec![
            "name: x".to_owned(),
            "metadata:".to_owned(),
            "  version: 1.0".to_owned(),
            "# a comment".to_owned(),
        ];
        let keys = top_level_keys(&fm);
        assert!(keys.contains(&"name".to_owned()));
        assert!(keys.contains(&"metadata".to_owned()));
        assert!(!keys.contains(&"version".to_owned()), "nested version is not top-level");
    }
}
