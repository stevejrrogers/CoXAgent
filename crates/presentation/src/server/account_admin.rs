//! Part of the server module split by concern — see server/mod.rs.
#![allow(clippy::wildcard_imports)]
//! Administering other people's accounts: create, change, reset, lock, remove.
//!
//! One rule covers them all, and every place that hands a role out (invites,
//! service tokens): nobody reaches above their own role.

use super::*;
use axum::http::HeaderMap;
use coxagent_application::AuthRole;

type Response = axum::response::Response;

/// Refuse unless the caller may hand out `role`. A hub without accounts has
/// nothing to protect.
pub(super) async fn may_grant(
    app: &AppState,
    headers: &HeaderMap,
    role: AuthRole,
) -> Result<(), Response> {
    let Some(auth) = &app.auth else {
        return Ok(());
    };
    match resolve_principal(auth, headers).await {
        Some(caller) if caller.role.may_administer(role) => Ok(()),
        _ => Err((
            StatusCode::FORBIDDEN,
            format!("your role cannot administer a {} account", role.label()),
        )
            .into_response()),
    }
}

/// The auth service, once the caller may act on the account `username`.
async fn over_account(
    app: &AppState,
    headers: &HeaderMap,
    username: &str,
) -> Result<Arc<dyn AuthPort>, Response> {
    let Some(auth) = app.auth.clone() else {
        return Err((StatusCode::NOT_IMPLEMENTED, "auth not configured").into_response());
    };
    let users = auth.list_users().await;
    let Some(target) = users.iter().find(|u| u.username == username) else {
        return Err((StatusCode::NOT_FOUND, "no such user").into_response());
    };
    may_grant(app, headers, target.role).await?;
    Ok(auth)
}

fn ok() -> Response {
    Json(serde_json::json!({ "ok": true })).into_response()
}

#[derive(serde::Deserialize)]
pub(super) struct UpdateUserReq {
    #[serde(default)]
    name: String,
    #[serde(default)]
    email: String,
    #[serde(default)]
    role: Option<String>,
}

#[derive(serde::Deserialize)]
pub(super) struct ResetPasswordReq {
    password: String,
}

#[derive(serde::Deserialize)]
pub(super) struct LockReq {
    locked: bool,
}

/// Create a user account.
pub(super) async fn create_user_ep(
    State(app): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<CreateUserReq>,
) -> axum::response::Response {
    let Some(auth) = app.auth.clone() else {
        return (StatusCode::NOT_IMPLEMENTED, "auth not configured").into_response();
    };
    if req.username.trim().is_empty() || req.password.is_empty() {
        return (StatusCode::BAD_REQUEST, "username and password required").into_response();
    }
    let username = req.username.trim();
    let role = match role_from_strict(req.role.as_deref()) {
        Ok(r) => r,
        Err(e) => return (StatusCode::BAD_REQUEST, e).into_response(),
    };
    if let Err(refusal) = may_grant(&app, &headers, role).await {
        return refusal;
    }
    if !auth.create_user(username, &req.password, role).await {
        return (StatusCode::CONFLICT, "that username is taken").into_response();
    }
    // Best-effort profile + project assignment on the freshly created account.
    if !req.name.trim().is_empty() || !req.email.trim().is_empty() {
        auth.update_user(username, req.name.trim(), req.email.trim(), None)
            .await;
    }
    for pid in &req.projects {
        auth.assign_project(username, pid).await;
    }
    Json(serde_json::json!({ "ok": true })).into_response()
}

/// Update a user's profile (name/email) and optionally role.
pub(super) async fn update_user_ep(
    State(app): State<AppState>,
    Path(username): Path<String>,
    headers: HeaderMap,
    Json(req): Json<UpdateUserReq>,
) -> Response {
    let auth = match over_account(&app, &headers, &username).await {
        Ok(auth) => auth,
        Err(refusal) => return refusal,
    };
    let role = match req.role.as_deref().map(|s| role_from_strict(Some(s))) {
        Some(Ok(r)) => Some(r),
        Some(Err(e)) => return (StatusCode::BAD_REQUEST, e).into_response(),
        None => None,
    };
    if let Some(role) = role {
        if let Err(refusal) = may_grant(&app, &headers, role).await {
            return refusal;
        }
    }
    if auth
        .update_user(&username, req.name.trim(), req.email.trim(), role)
        .await
    {
        ok()
    } else {
        (StatusCode::NOT_FOUND, "no such user").into_response()
    }
}

/// Reset a user's password, which signs them out everywhere.
pub(super) async fn reset_password_ep(
    State(app): State<AppState>,
    Path(username): Path<String>,
    headers: HeaderMap,
    Json(req): Json<ResetPasswordReq>,
) -> Response {
    let auth = match over_account(&app, &headers, &username).await {
        Ok(auth) => auth,
        Err(refusal) => return refusal,
    };
    if req.password.len() < 8 {
        return (StatusCode::BAD_REQUEST, "password too short").into_response();
    }
    if auth.set_password(&username, &req.password).await {
        ok()
    } else {
        (StatusCode::NOT_FOUND, "no such user").into_response()
    }
}

/// Lock or unlock an account. Locking ends its sessions and personal tokens at
/// their next request, on every hub sharing the database.
pub(super) async fn lock_user_ep(
    State(app): State<AppState>,
    Path(username): Path<String>,
    headers: HeaderMap,
    Json(req): Json<LockReq>,
) -> Response {
    let auth = match over_account(&app, &headers, &username).await {
        Ok(auth) => auth,
        Err(refusal) => return refusal,
    };
    if auth.set_locked(&username, req.locked).await {
        ok()
    } else {
        (StatusCode::CONFLICT, "cannot lock the last admin").into_response()
    }
}

/// Delete a user account and its personal tokens.
pub(super) async fn delete_user_ep(
    State(app): State<AppState>,
    Path(username): Path<String>,
    headers: HeaderMap,
) -> Response {
    let auth = match over_account(&app, &headers, &username).await {
        Ok(auth) => auth,
        Err(refusal) => return refusal,
    };
    if auth.delete_user(&username).await {
        ok()
    } else {
        (StatusCode::CONFLICT, "cannot delete the last admin").into_response()
    }
}
