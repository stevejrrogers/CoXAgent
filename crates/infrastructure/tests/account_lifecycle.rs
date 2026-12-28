//! What happens to someone's sessions and tokens when their account changes.
//! Both account stores must answer alike; the Postgres one is asked through a
//! second hub, because that is where a stale cache would show.
#![allow(clippy::unwrap_used)]

mod common;
use coxagent_application::auth::{AuthPort, AuthRole, LoginResult};
use coxagent_infrastructure::{FileAuthService, SqlAuthService};

async fn sign_in(hub: &dyn AuthPort, name: &str, password: &str) -> String {
    match hub.login(name, password, None).await {
        LoginResult::Ok(token) => token,
        other => panic!("{name} cannot sign in: {other:?}"),
    }
}

/// `act` changes accounts, `watch` is where the person is signed in.
async fn check(act: &dyn AuthPort, watch: &dyn AuthPort) {
    assert!(act.create_user("root", "root-pw", AuthRole::Super).await);
    assert!(act.create_user("ann", "ann-pw", AuthRole::Admin).await);
    let token = act
        .create_token_for("user:ann:cli", AuthRole::Admin, Some("ann"))
        .await
        .unwrap();

    // A taken name is refused and the account behind it left alone.
    assert!(!act.create_user("ann", "stolen", AuthRole::Super).await);
    let session = sign_in(watch, "ann", "ann-pw").await;
    assert_eq!(
        watch.user_for(&session).await.unwrap().role,
        AuthRole::Admin
    );

    // A demotion reaches the token she already holds.
    assert!(act.update_user("ann", "", "", Some(AuthRole::Be)).await);
    let principal = watch.principal_for_bearer(&token).await.unwrap();
    assert_eq!(principal.role, AuthRole::Be);

    // A new password ends her sessions, not her tokens.
    assert!(act.set_password("ann", "ann-pw-2").await);
    assert!(watch.user_for(&session).await.is_none());
    assert!(watch.principal_for_bearer(&token).await.is_some());

    // Locked: nothing works. Unlocked: only what she signs in for again.
    let session = sign_in(watch, "ann", "ann-pw-2").await;
    assert!(act.set_locked("ann", true).await);
    assert_eq!(act.locked_users().await, ["ann"]);
    assert!(watch.user_for(&session).await.is_none());
    assert!(watch.principal_for_bearer(&token).await.is_none());
    assert!(watch.issue_session("ann").await.is_none());
    let refused = watch.login("ann", "ann-pw-2", None).await;
    assert_eq!(refused, LoginResult::Denied);
    assert!(act.set_locked("ann", false).await);
    assert!(watch.user_for(&session).await.is_none());

    // Whoever takes her name later inherits nothing.
    let session = sign_in(watch, "ann", "ann-pw-2").await;
    assert!(act.delete_user("ann").await);
    assert!(act.create_user("ann", "other-pw", AuthRole::Admin).await);
    assert!(watch.user_for(&session).await.is_none());
    assert!(watch.principal_for_bearer(&token).await.is_none());

    // Someone who can administer the hub always remains.
    assert!(act.set_locked("ann", true).await);
    assert!(!act.set_locked("root", true).await);
    assert!(!act.delete_user("root").await);
    assert!(!act.set_locked("nobody", true).await);
}

#[tokio::test]
async fn accounts_in_a_file() {
    let dir = tempfile::tempdir().unwrap();
    let hub = FileAuthService::open(&dir.path().join("auth.json")).unwrap();
    check(&hub, &hub).await;
}

#[tokio::test]
async fn accounts_in_postgres_shared_by_two_hubs() {
    let Some(db) = common::claim_or_skip().await else {
        return;
    };
    let one = SqlAuthService::connect(&db.dsn()).await.unwrap();
    let two = SqlAuthService::connect(&db.dsn()).await.unwrap();
    check(&one, &two).await;
}
