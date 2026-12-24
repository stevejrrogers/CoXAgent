//! Web global-scope gate: the dashboard's scripts are CLASSIC scripts sharing
//! one global scope, loaded in order — a top-level `function` defined twice
//! means the last loader silently wins. Three `copyText` variants coexisted
//! this way and broke every MCP token copy button; `cancelEdit` (docs) was
//! shadowed by `cancelEdit(id)` (chat) and the Wiki Cancel button re-rendered
//! the chat list. This gate fails ANY top-level function name declared in two
//! places across the dashboard scripts.

#![allow(clippy::expect_used)]

use std::collections::HashMap;
use std::process::Command;

#[test]
fn no_top_level_function_is_declared_twice_across_the_dashboard_scripts() {
    let repo = format!("{}/../..", env!("CARGO_MANIFEST_DIR"));
    let out = Command::new("git")
        .args([
            "-C",
            &repo,
            "ls-files",
            "--",
            ":/crates/presentation/src/web/js/*.js",
        ])
        .output()
        .expect("git ls-files runs");
    assert!(out.status.success(), "git ls-files failed");
    let files: Vec<String> = String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter(|p| !p.ends_with(".min.js") && !p.contains("mermaid"))
        .map(str::to_owned)
        .collect();
    assert!(
        !files.is_empty(),
        "no dashboard scripts found — wrong path?"
    );

    // name → every "file:line" that declares it at column 0.
    let mut decls: HashMap<String, Vec<String>> = HashMap::new();
    for f in &files {
        let text = std::fs::read_to_string(format!("{repo}/{f}")).expect("script readable");
        for (i, line) in text.lines().enumerate() {
            let Some(rest) = line.strip_prefix("function ") else {
                continue; // top-level only: nested defs are file-local risk
            };
            let name: String = rest
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '$')
                .collect();
            if !name.is_empty() {
                decls
                    .entry(name)
                    .or_default()
                    .push(format!("{f}:{}", i + 1));
            }
        }
    }

    let mut dups: Vec<String> = decls
        .iter()
        .filter(|(_, sites)| sites.len() > 1)
        .map(|(name, sites)| format!("{name}: {}", sites.join(", ")))
        .collect();
    dups.sort();
    assert!(
        dups.is_empty(),
        "top-level function(s) declared more than once — in one shared classic \
         scope the last loader silently wins; rename one side:\n{}",
        dups.join("\n")
    );
}
