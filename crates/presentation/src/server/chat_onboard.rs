// Part of the server module split by concern — see server/mod.rs.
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
                let owned = run_blocking(super::project_import::refused_import_owned_by_registered(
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
