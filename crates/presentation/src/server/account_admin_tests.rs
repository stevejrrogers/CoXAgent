//! Who may do what to whose account, through the real `auth_mw` and a real
//! account store: nobody ends up with more than they were given.

use super::*;
use axum::body::Body;
use coxagent_application::{AuthRole, LoginResult};
use coxagent_infrastructure::{FileAuthService, MemoryAuditSink};
use tower::ServiceExt;

const PASSWORD: &str = "ChangeMe12345!";

struct Hub {
    router: Router,
    auth: Arc<dyn AuthPort>,
    _dir: tempfile::TempDir,
}

impl Hub {
    /// One account per role, named after it.
    async fn new() -> Self {
        let dir = tempfile::tempdir().expect("tempdir");
        let auth: Arc<dyn AuthPort> =
            Arc::new(FileAuthService::open(&dir.path().join("auth.json")).expect("auth"));
        for (name, role) in [
            ("super", AuthRole::Super),
            ("admin", AuthRole::Admin),
            ("lead", AuthRole::Manager),
            ("dev", AuthRole::Be),
        ] {
            assert!(auth.create_user(name, PASSWORD, role).await);
        }
        let state = build_state(
            Vec::new(),
            Arc::new(MemoryAuditSink::default()),
            HubExtras {
                auth: Some(Arc::clone(&auth)),
                hub_dir: Some(dir.path().to_path_buf()),
                ..Default::default()
            },
        )
        .await;
        let router = Router::new()
            .route("/api/auth/users", get(list_users_ep).post(create_user_ep))
            .route(
                "/api/auth/users/:username",
                axum::routing::delete(delete_user_ep).patch(update_user_ep),
            )
            .route(
                "/api/auth/users/:username/password",
                post(reset_password_ep),
            )
            .route("/api/auth/users/:username/lock", post(lock_user_ep))
            .route("/api/auth/tokens", post(create_token_ep))
            .route("/api/auth/my/tokens", post(create_my_token_ep))
            .route("/api/auth/profile", post(self_profile_ep))
            .route("/api/workspace/invites", post(invite_create_ep))
            .route("/api/workspace/join", post(join_ep))
            .route_layer(axum::middleware::from_fn_with_state(state.clone(), auth_mw))
            .with_state(state);
        Self {
            router,
            auth,
            _dir: dir,
        }
    }

    async fn sign_in(&self, name: &str) -> String {
        match self.auth.login(name, PASSWORD, None).await {
            LoginResult::Ok(token) => token,
            other => panic!("{name} cannot sign in: {other:?}"),
        }
    }

    async fn call(
        &self,
        session: &str,
        method: &str,
        path: &str,
        body: &str,
    ) -> axum::response::Response {
        let req = Request::builder()
            .method(method)
            .uri(path)
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::COOKIE, format!("{SESSION_COOKIE}={session}"))
            .body(Body::from(body.to_owned()))
            .expect("request");
        self.router.clone().oneshot(req).await.expect("response")
    }

    async fn status(&self, session: &str, method: &str, path: &str, body: &str) -> StatusCode {
        self.call(session, method, path, body).await.status()
    }

    async fn role_of(&self, name: &str) -> Option<AuthRole> {
        let users = self.auth.list_users().await;
        users.iter().find(|u| u.username == name).map(|u| u.role)
    }
}

#[tokio::test]
async fn a_lead_cannot_reach_an_admin_account_or_become_one() {
    let hub = Hub::new().await;
    let lead = hub.sign_in("lead").await;
    for (method, path, body) in [
        (
            "POST",
            "/api/auth/users/admin/password",
            r#"{"password":"Taken12345!"}"#,
        ),
        (
            "POST",
            "/api/auth/users/super/password",
            r#"{"password":"Taken12345!"}"#,
        ),
        ("POST", "/api/auth/users/admin/lock", r#"{"locked":true}"#),
        ("PATCH", "/api/auth/users/lead", r#"{"role":"super"}"#),
        ("PATCH", "/api/auth/users/admin", r#"{"role":"ba"}"#),
        ("DELETE", "/api/auth/users/admin", ""),
        (
            "POST",
            "/api/auth/users",
            r#"{"username":"x","password":"Taken12345!","role":"admin"}"#,
        ),
        (
            "POST",
            "/api/auth/tokens",
            r#"{"label":"x","role":"admin"}"#,
        ),
        (
            "POST",
            "/api/workspace/invites",
            r#"{"role":"super","projects":[]}"#,
        ),
    ] {
        let status = hub.status(&lead, method, path, body).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{method} {path} {body}");
    }
    assert_eq!(hub.role_of("lead").await, Some(AuthRole::Manager));
    assert_eq!(hub.role_of("admin").await, Some(AuthRole::Admin));
    hub.sign_in("admin").await;

    // What a lead is there for still works.
    let body = r#"{"username":"new","password":"Fresh12345!","role":"be"}"#;
    assert_eq!(
        hub.status(&lead, "POST", "/api/auth/users", body).await,
        StatusCode::OK
    );
}

#[tokio::test]
async fn a_developer_cannot_mint_an_invite() {
    let hub = Hub::new().await;
    let dev = hub.sign_in("dev").await;
    for role in ["super", "admin", "viewer"] {
        let body = format!(r#"{{"role":"{role}","projects":[]}}"#);
        let status = hub
            .status(&dev, "POST", "/api/workspace/invites", &body)
            .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{role}");
    }
}

#[tokio::test]
async fn an_invite_cannot_take_over_an_existing_account() {
    let hub = Hub::new().await;
    let admin = hub.sign_in("admin").await;
    let invite = hub
        .call(
            &admin,
            "POST",
            "/api/workspace/invites",
            r#"{"role":"viewer","projects":[]}"#,
        )
        .await;
    let bytes = axum::body::to_bytes(invite.into_body(), usize::MAX)
        .await
        .expect("body");
    let invite: serde_json::Value = serde_json::from_slice(&bytes).expect("json");
    let join = serde_json::json!({
        "token": invite["token"], "username": "super", "password": "Taken12345!",
    });
    let status = hub
        .status("", "POST", "/api/workspace/join", &join.to_string())
        .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(hub.role_of("super").await, Some(AuthRole::Super));
    hub.sign_in("super").await;
}

#[tokio::test]
async fn locking_an_account_ends_its_session_and_its_token() {
    let hub = Hub::new().await;
    let (admin, dev) = (hub.sign_in("admin").await, hub.sign_in("dev").await);
    let token = hub
        .auth
        .create_token_for("user:dev:cli", AuthRole::Be, Some("dev"))
        .await
        .expect("token");
    assert!(hub.auth.user_for(&dev).await.is_some());
    assert!(hub.auth.principal_for_bearer(&token).await.is_some());

    let lock = "/api/auth/users/dev/lock";
    let locked = hub.status(&admin, "POST", lock, r#"{"locked":true}"#).await;
    assert_eq!(locked, StatusCode::OK);
    assert!(hub.auth.user_for(&dev).await.is_none());
    assert!(hub.auth.principal_for_bearer(&token).await.is_none());
    assert_eq!(
        hub.auth.login("dev", PASSWORD, None).await,
        LoginResult::Denied
    );

    // Unlocking lets the person sign in again; the old session stays dead.
    hub.status(&admin, "POST", lock, r#"{"locked":false}"#)
        .await;
    assert!(hub.auth.user_for(&dev).await.is_none());
    hub.sign_in("dev").await;
}

#[tokio::test]
async fn changing_your_password_signs_out_every_device_but_this_one() {
    let hub = Hub::new().await;
    let (here, elsewhere) = (hub.sign_in("dev").await, hub.sign_in("dev").await);
    let changed = hub
        .call(
            &here,
            "POST",
            "/api/auth/profile",
            r#"{"name":"Dev","password":"Fresh12345!"}"#,
        )
        .await;
    assert_eq!(changed.status(), StatusCode::OK);
    let cookie = changed.headers()[header::SET_COOKIE]
        .to_str()
        .expect("cookie")
        .to_owned();
    let renewed = cookie
        .split(['=', ';'])
        .nth(1)
        .expect("token in the cookie");
    assert!(hub.auth.user_for(elsewhere.as_str()).await.is_none());
    assert_eq!(
        hub.auth.user_for(renewed).await.map(|u| u.username),
        Some("dev".to_owned())
    );
}
