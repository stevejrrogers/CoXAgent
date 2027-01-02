//! Part of the server module split by concern — see server/mod.rs.
//! Chat-driven project onboarding: the bridge that makes `ACTION: new_project`
//! and `ACTION: import` real. The chat prompt has advertised both for months
//! while nothing installed the callbacks — users confirmed the action and got
//! "not wired (run coxagent hub directly)". The bridge reuses the SAME factory
//! and guards as the HTTP endpoints, so chat is a second door into one path,
//! never a second implementation.

#![allow(clippy::wildcard_imports)]

use super::factory::NewProjectReq;
use super::*;
use coxagent_application::use_cases::{ImportProjectFn, NewProjectFn};
use std::path::PathBuf;

/// Run an async onboarding future from inside the chat reply's SYNC callback.
/// The callbacks are `Fn(...) -> Result<String, String>` by contract and run
/// on the multi-thread runtime, so `block_in_place` + `block_on` is safe
/// (never on a current-thread runtime — the hub is multi-thread).
fn run_blocking<F, T>(fut: F) -> T
where
    F: std::future::Future<Output = T>,
{
    tokio::task::block_in_place(|| tokio::runtime::Handle::current().block_on(fut))
}

/// Register a factory-built handle exactly like `create_project` does:
/// into the live project map and the ordering, first-writer-wins on the id.
async fn register(app: &AppState, handle: ProjectHandle) -> Result<String, String> {
    let id = handle.id.clone();
    {
        let mut map = app.projects.write().await;
        if map.contains_key(&id) {
            return Err(format!("project id '{id}' already exists"));
        }
        map.insert(id.clone(), handle);
        app.order.write().await.push(id.clone());
    }
    Ok(id)
}

/// The two chat callbacks, or `None` outside hub mode (no factory). Installed
/// on every `RunChatReplyUseCase` the server builds.
pub(super) fn chat_project_fns(app: &AppState) -> Option<(NewProjectFn, ImportProjectFn)> {
    let factory = app.factory.clone()?;

    let fac = factory.clone();
    let app_new = app.clone();
    let new_project: NewProjectFn = std::sync::Arc::new(move |name: String, alias| {
        let req = NewProjectReq {
            name: name.trim().to_owned(),
            alias,
            ..NewProjectReq::default()
        };
        let handle = run_blocking(fac(req)).map_err(|e| e.to_string())?;
        let id = run_blocking(register(&app_new, handle))?;
        Ok(format!(
            "✅ Project '{id}' created. It starts PAUSED — open it from the \
             project switcher and press Start when you want agents on it."
        ))
    });

    let app_imp = app.clone();
    let import_project: ImportProjectFn =
        std::sync::Arc::new(move |path: String, name: String, alias| {
            let path = path.trim().to_owned();
            // A git URL in the path slot imports by clone — the chat action
            // predates git_url support and only ever took a local path.
            let is_url = path.starts_with("git@")
                || path.starts_with("https://")
                || path.starts_with("http://");
            if !is_url {
                // Same refusals as the HTTP door (system dirs, registered
                // trees) — a chat message must not reach further than a form.
                if super::project_import::refused_import_path(Some(&path)).is_some() {
                    return Err("that path is refused (system directory or not importable)".into());
                }
                let owned =
                    run_blocking(super::project_import::refused_import_owned_by_registered(
                        &app_imp,
                        Some(&path),
                    ));
                if owned.is_some() {
                    return Err("a registered project already owns that tree".into());
                }
            }
            let req = NewProjectReq {
                name: name.trim().to_owned(),
                alias,
                existing: (!is_url).then(|| PathBuf::from(&path)),
                git_url: is_url.then(|| path.clone()),
                ..NewProjectReq::default()
            };
            let handle = run_blocking(factory(req)).map_err(|e| e.to_string())?;
            let id = run_blocking(register(&app_imp, handle))?;
            Ok(format!(
                "✅ Imported as '{id}' from {path}. Stack detected and config \
                 pre-filled; it starts PAUSED — review Settings → Git (auto-PR), \
                 then press Start."
            ))
        });

    Some((new_project, import_project))
}

/// Deterministic `/add` chat command — zero LLM, so it works on a fresh
/// install before any engine is signed in. Returns `true` when the message
/// was an onboarding command and has been fully handled (persisted + replied).
///
/// Forms:
///   /add                          → usage help
///   /add <path-or-git-url>        → import; name derived from the last segment
///   /add <src> :: Name            → explicit display name
///   /add <src> :: Name :: ALIAS   → explicit ticket alias too
///   /new <Name> [:: ALIAS]        → greenfield project
pub(super) async fn handle_onboard_command(
    app: &AppState,
    user: &str,
    body: &str,
    channel: &str,
) -> bool {
    let trimmed = body.trim();
    let (is_add, rest) = if let Some(r) = trimmed.strip_prefix("/add") {
        (true, r)
    } else if let Some(r) = trimmed.strip_prefix("/new") {
        (false, r)
    } else {
        return false;
    };
    if !rest.is_empty() && !rest.starts_with(' ') {
        return false; // "/additional" is not our command
    }
    // Echo the command into the channel so the transcript reads as a dialog.
    let _ = super::chat::deliver_syschat(app, user, trimmed, channel, Vec::new()).await;
    let reply = |app: &AppState, text: String, channel: String| {
        let app = app.clone();
        async move {
            let _ = super::chat::deliver_syschat(&app, "SYSTEM", &text, &channel, Vec::new()).await;
        }
    };

    let Some((new_project, import_project)) = chat_project_fns(app) else {
        reply(
            app,
            "Onboarding needs hub mode (no project factory here).".to_owned(),
            channel.to_owned(),
        )
        .await;
        return true;
    };

    let args = rest.trim();
    if args.is_empty() {
        reply(
            app,
            "Usage: `/add <path-or-git-url> [:: Name [:: ALIAS]]` to adopt a \
             codebase, or `/new <Name> [:: ALIAS]` for a fresh project. Works \
             without any AI engine — detection and config are deterministic."
                .to_owned(),
            channel.to_owned(),
        )
        .await;
        return true;
    }

    let parts: Vec<&str> = args.splitn(3, "::").map(str::trim).collect();
    let outcome = if is_add {
        let raw = parts.first().copied().unwrap_or_default();
        // `~` expands here: the chat box is a shell to the user, and a path
        // they would type in a terminal must mean the same thing.
        let src = if let Some(rest) = raw.strip_prefix("~/") {
            std::env::var("HOME").map_or_else(|_| raw.to_owned(), |h| format!("{h}/{rest}"))
        } else {
            raw.to_owned()
        };
        // Default the name to the last path/URL segment — the user already
        // named their project when they named the folder or repo.
        let derived = src
            .trim_end_matches('/')
            .trim_end_matches(".git")
            .rsplit(['/', ':'])
            .next()
            .unwrap_or("project")
            .to_owned();
        let name = parts
            .get(1)
            .copied()
            .filter(|s| !s.is_empty())
            .map_or(derived, str::to_owned);
        let alias = parts
            .get(2)
            .copied()
            .map(str::to_owned)
            .filter(|s| !s.is_empty());
        // Called directly on the worker thread: the callback brings its own
        // block_in_place bridge (a spawn_blocking thread would panic there).
        import_project(src, name, alias)
    } else {
        let name = parts.first().copied().unwrap_or_default().to_owned();
        let alias = parts
            .get(1)
            .copied()
            .map(str::to_owned)
            .filter(|s| !s.is_empty());
        if name.is_empty() {
            Err("Usage: /new <Name> [:: ALIAS]".to_owned())
        } else {
            new_project(name, alias)
        }
    };

    let text = match outcome {
        Ok(msg) => msg,
        Err(e) => format!("❌ {e}"),
    };
    reply(app, text, channel.to_owned()).await;
    true
}
