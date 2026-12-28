//! `SqlAuthService` — a Postgres-backed [`AuthPort`]. Accounts, project
//! membership, API tokens, 2FA secrets, and login sessions live in the shared
//! database so a team's collaborative auth data is server-side (not a local
//! `auth.json`). Sessions are persisted (with a wall-clock expiry) and restored
//! on connect, so a hub restart never signs anyone out. Brute-force counters
//! stay in memory (per-instance, ephemeral — a lockout resetting on restart is
//! harmless).

use argon2::password_hash::{PasswordHash, PasswordVerifier};
use argon2::Argon2;
use async_trait::async_trait;
use coxagent_application::auth::{
    AuthPort, AuthRole, AuthUser, LoginResult, SessionInfo, TokenInfo,
};
use deadpool_postgres::Pool;
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

mod sessions;
use sessions::Session;

use crate::auth::{hash_password, mint_token, now_rfc3339, sha256_hex, unix_now};

const MAX_FAILS: u32 = 5;
const LOCKOUT: Duration = Duration::from_secs(15 * 60);

const INIT_SQL: &str = "
CREATE TABLE IF NOT EXISTS auth_users (
    username    TEXT PRIMARY KEY,
    hash        TEXT NOT NULL,
    role        TEXT NOT NULL,
    totp_secret TEXT,
    projects    JSONB NOT NULL DEFAULT '[]',
    name        TEXT NOT NULL DEFAULT '',
    email       TEXT NOT NULL DEFAULT ''
);
ALTER TABLE auth_users ADD COLUMN IF NOT EXISTS name  TEXT NOT NULL DEFAULT '';
ALTER TABLE auth_users ADD COLUMN IF NOT EXISTS email TEXT NOT NULL DEFAULT '';
ALTER TABLE auth_users ADD COLUMN IF NOT EXISTS locked BOOLEAN NOT NULL DEFAULT FALSE;
ALTER TABLE auth_users ADD COLUMN IF NOT EXISTS epoch  BIGINT NOT NULL DEFAULT 0;
CREATE TABLE IF NOT EXISTS auth_tokens (
    label   TEXT PRIMARY KEY,
    role    TEXT NOT NULL,
    hash    TEXT NOT NULL,
    created TEXT NOT NULL
);
ALTER TABLE auth_tokens ADD COLUMN IF NOT EXISTS owner TEXT NOT NULL DEFAULT '';
CREATE TABLE IF NOT EXISTS auth_sessions (
    token    TEXT PRIMARY KEY,
    username TEXT NOT NULL,
    role     TEXT NOT NULL,
    expires  BIGINT NOT NULL,
    label    TEXT NOT NULL DEFAULT '',
    at       TEXT NOT NULL DEFAULT ''
);
ALTER TABLE auth_sessions ADD COLUMN IF NOT EXISTS epoch BIGINT NOT NULL DEFAULT 0;";

#[derive(Default)]
struct Attempts {
    fails: u32,
    locked_until: Option<Instant>,
}

/// Postgres-backed auth service with in-memory sessions.
pub struct SqlAuthService {
    pool: Pool,
    /// Fast in-memory cache of live sessions; the durable copy is Redis (native
    /// TTL) when configured, else the `auth_sessions` Postgres table.
    sessions: Mutex<HashMap<String, Session>>,
    /// When set, sessions live in Redis as `cox:auth:session:*` TTL keys.
    redis: Option<redis::Client>,
    attempts: Mutex<HashMap<String, Attempts>>,
    /// Pending (unconfirmed) 2FA secrets, keyed by username, until `enable_2fa`.
    pending_2fa: Mutex<HashMap<String, String>>,
}

fn role_str(role: AuthRole) -> &'static str {
    role.as_str()
}

fn role_from(s: &str) -> AuthRole {
    AuthRole::from_str_lenient(s)
}

impl SqlAuthService {
    /// Connect to `dsn` and ensure the auth tables exist.
    ///
    /// # Errors
    /// Returns a message if the pool cannot be built or migration fails.
    pub async fn connect(dsn: &str) -> Result<Self, String> {
        let pool = crate::pg::pool(dsn, "auth").await?;
        let svc = Self {
            pool,
            sessions: Mutex::new(HashMap::new()),
            redis: None,
            attempts: Mutex::new(HashMap::new()),
            pending_2fa: Mutex::new(HashMap::new()),
        };
        svc.client()
            .await?
            .batch_execute(INIT_SQL)
            .await
            .map_err(|e| format!("auth migrate: {e}"))?;
        Ok(svc)
    }

    /// Route session storage through Redis (native-TTL keys) instead of the
    /// Postgres `auth_sessions` table. Call before serving so restored sessions
    /// come from Redis. The first command establishes the connection (lazy).
    ///
    /// # Errors
    /// Returns a message if the Redis URL is invalid.
    pub fn with_redis(mut self, url: &str) -> Result<Self, String> {
        self.redis = Some(redis::Client::open(url).map_err(|e| format!("auth redis open: {e}"))?);
        Ok(self)
    }

    /// UPSERT an admin from the environment (env is authoritative each launch).
    ///
    /// # Errors
    /// Returns a message if hashing or the write fails.
    pub async fn bootstrap_admin(&self, username: &str, password: &str) -> Result<(), String> {
        let hash = hash_password(password)?;
        self.client()
            .await?
            .execute(
                "INSERT INTO auth_users (username, hash, role) VALUES ($1, $2, 'super')
                 ON CONFLICT (username) DO UPDATE SET hash = EXCLUDED.hash, role = 'super', locked = FALSE",
                &[&username, &hash],
            )
            .await
            .map(|_| ())
            .map_err(|e| format!("bootstrap admin: {e}"))
    }

    async fn client(&self) -> Result<deadpool_postgres::Client, String> {
        self.pool
            .get()
            .await
            .map_err(|e| format!("connection: {e}"))
    }

    /// Whether taking `username` away would leave nobody able to administer the
    /// hub. A failed query counts as yes.
    async fn is_last_admin(&self, client: &deadpool_postgres::Client, username: &str) -> bool {
        client
            .query_one(
                "SELECT EXISTS (SELECT 1 FROM auth_users
                                WHERE username = $1 AND role IN ('admin','super'))
                    AND NOT EXISTS (SELECT 1 FROM auth_users
                                    WHERE username <> $1 AND role IN ('admin','super')
                                      AND NOT locked)",
                &[&username],
            )
            .await
            .map_or(true, |row| row.get(0))
    }

    /// Mint an API token under `label` with `role`, recording `owner` (empty
    /// for a service token). Returns the plaintext secret exactly once, or
    /// `None` when the label is taken or the write fails.
    async fn mint_token_row(&self, label: &str, role: AuthRole, owner: &str) -> Option<String> {
        let client = self.client().await.ok()?;
        if client
            .query_opt("SELECT 1 FROM auth_tokens WHERE label = $1", &[&label])
            .await
            .ok()
            .flatten()
            .is_some()
        {
            return None; // label taken
        }
        let secret = mint_token();
        client
            .execute(
                "INSERT INTO auth_tokens (label, role, hash, created, owner)
                 VALUES ($1, $2, $3, $4, $5)",
                &[
                    &label,
                    &role_str(role),
                    &sha256_hex(&secret),
                    &now_rfc3339(),
                    &owner,
                ],
            )
            .await
            .ok()?;
        Some(secret)
    }

    fn is_locked(&self, username: &str) -> bool {
        self.attempts.lock().is_ok_and(|a| {
            a.get(username)
                .and_then(|x| x.locked_until)
                .is_some_and(|t| t > Instant::now())
        })
    }

    fn record_failure(&self, username: &str) {
        if let Ok(mut a) = self.attempts.lock() {
            let e = a.entry(username.to_owned()).or_default();
            e.fails += 1;
            if e.fails >= MAX_FAILS {
                e.locked_until = Some(Instant::now() + LOCKOUT);
                e.fails = 0;
            }
        }
    }

    fn clear_failures(&self, username: &str) {
        if let Ok(mut a) = self.attempts.lock() {
            a.remove(username);
        }
    }
}

#[async_trait]
impl AuthPort for SqlAuthService {
    async fn login(&self, username: &str, password: &str, totp: Option<&str>) -> LoginResult {
        if self.is_locked(username) {
            return LoginResult::Denied;
        }
        let Ok(client) = self.client().await else {
            return LoginResult::Denied;
        };
        let row = client
            .query_opt(
                "SELECT hash, totp_secret FROM auth_users WHERE username = $1",
                &[&username],
            )
            .await
            .ok()
            .flatten();
        let Some(row) = row else {
            self.record_failure(username);
            return LoginResult::Denied;
        };
        let hash: String = row.get(0);
        let totp_secret: Option<String> = row.get(1);

        let verified = PasswordHash::new(&hash)
            .ok()
            .and_then(|p| {
                Argon2::default()
                    .verify_password(password.as_bytes(), &p)
                    .ok()
            })
            .is_some();
        if !verified {
            self.record_failure(username);
            return LoginResult::Denied;
        }
        if let Some(secret) = totp_secret {
            let Some(code) = totp else {
                return LoginResult::TotpRequired;
            };
            if !crate::totp::verify(&secret, code, unix_now()) {
                self.record_failure(username);
                return LoginResult::Denied;
            }
        }
        self.clear_failures(username);
        self.open_session(username)
            .await
            .map_or(LoginResult::Denied, LoginResult::Ok)
    }

    /// Passwordless session mint for SSO/OIDC — the IdP has already vouched for
    /// the identity, so this mirrors `login`'s session persistence (no
    /// credential check) for an existing user. `None` when the user is unknown.
    async fn issue_session(&self, username: &str) -> Option<String> {
        self.open_session(username).await
    }

    async fn attach_device(&self, token: &str, device: &str) {
        self.label_session(token, device).await;
    }

    async fn sessions_for(&self, username: &str, current_token: &str) -> Vec<SessionInfo> {
        self.devices_of(username, current_token)
    }

    async fn user_for(&self, token: &str) -> Option<AuthUser> {
        let session = self.session(token).await?;
        // Resolve the account FRESH per request (same fix as the file store):
        // the session snapshot made role promotions and membership grants
        // invisible until the person logged out and back in. The epoch and the
        // lock are read here too, which is what ends a session everywhere.
        let row = self
            .client()
            .await
            .ok()?
            .query_opt(
                "SELECT name, email, role, projects FROM auth_users
                 WHERE username = $1 AND epoch = $2 AND NOT locked",
                &[&session.username, &session.epoch],
            )
            .await
            .ok()
            .flatten()?;
        Some(AuthUser {
            username: session.username,
            name: row.get(0),
            email: row.get(1),
            role: role_from(&row.get::<_, String>(2)),
            projects: serde_json::from_value(row.get(3)).unwrap_or_default(),
        })
    }

    async fn logout(&self, token: &str) {
        self.close_session(token).await;
    }

    async fn principal_for_bearer(&self, token: &str) -> Option<AuthUser> {
        let row = self
            .client()
            .await
            .ok()?
            .query_opt(
                "SELECT t.label, t.role, t.owner, u.role, u.projects
                 FROM auth_tokens t
                 LEFT JOIN auth_users u ON u.username = t.owner AND NOT u.locked
                 WHERE t.hash = $1",
                &[&sha256_hex(token)],
            )
            .await
            .ok()
            .flatten()?;
        // A personal token IS its owner: role and memberships are read live, so
        // a demotion, a lock or a deletion reaches the token on its very next
        // call. Service tokens (owner '') keep the role they were minted with
        // and no projects.
        let (role, projects) = if row.get::<_, &str>(2).is_empty() {
            (row.get::<_, String>(1), Vec::new())
        } else {
            let projects = row.get::<_, Option<serde_json::Value>>(4)?;
            (
                row.get::<_, Option<String>>(3)?,
                serde_json::from_value(projects).unwrap_or_default(),
            )
        };
        Some(AuthUser {
            username: format!("svc:{}", row.get::<_, String>(0)),
            name: String::new(),
            email: String::new(),
            role: role_from(&role),
            projects,
        })
    }

    async fn create_token(&self, label: &str, role: AuthRole) -> Option<String> {
        self.mint_token_row(label, role, "").await
    }

    async fn create_token_for(
        &self,
        label: &str,
        role: AuthRole,
        owner: Option<&str>,
    ) -> Option<String> {
        self.mint_token_row(label, role, owner.unwrap_or_default())
            .await
    }

    /// Harvest a personal bearer token at login time on the same self-service
    /// path as `/my/tokens` (`user:{name}:{...}` prefix), bound to the user's OWN
    /// role. Idempotent per user: once one exists we neither re-mint nor re-issue
    /// the plaintext (only its hash is stored), so `Some` comes back exactly on
    /// first harvest and `None` thereafter without erroring — matching how every
    /// other token secret in this store is returned only once.
    async fn auto_issue_personal_token(&self, username: &str) -> Option<String> {
        let prefix = format!("user:{}:", username.to_ascii_lowercase());
        let client = self.client().await.ok()?;
        // Match on exact prefix equality, never LIKE: `create_user` only
        // rejects empty names, so a username may itself contain `_` or `%`,
        // and a LIKE pattern built from it would match other users' tokens —
        // fatal for the backfill below, which WRITES an owner onto what it
        // matches. `left(label, char_length(prefix)) = prefix` is the same
        // intent with no wildcard semantics.
        if client
            .query_opt(
                "SELECT 1 FROM auth_tokens
                 WHERE left(label, char_length($1::text)) = $1::text",
                &[&prefix],
            )
            .await
            .ok()
            .flatten()
            .is_some()
        {
            // Self-heal (CXA-F350): tokens minted before the owner column
            // existed carry owner '' — backfill it from the label's namespace
            // so their bearer inherits the member's project reach too. Still
            // no re-mint, no secret re-issue.
            let _ = client
                .execute(
                    "UPDATE auth_tokens SET owner = $2
                     WHERE owner = '' AND left(label, char_length($1::text)) = $1::text",
                    &[&prefix, &username],
                )
                .await;
            return None;
        }
        // Bind to the caller's own stored role — never an elevation.
        let role_str = client
            .query_opt(
                "SELECT role FROM auth_users WHERE username = $1",
                &[&username],
            )
            .await
            .ok()
            .flatten()?
            .get::<_, Option<String>>(0)?;
        // Same path as create_my_token_ep(): mint via create_token_for under
        // the user-prefixed label with the caller as owner — a deterministic
        // label keeps re-login idempotent, and the owner column is what binds
        // the bearer to the member's project memberships.
        self.create_token_for(
            &format!("{prefix}remote-store"),
            role_from(&role_str),
            Some(username),
        )
        .await
    }

    async fn list_tokens(&self) -> Vec<TokenInfo> {
        let Ok(client) = self.client().await else {
            return Vec::new();
        };
        client
            .query(
                "SELECT label, role, created FROM auth_tokens ORDER BY created DESC",
                &[],
            )
            .await
            .map(|rows| {
                rows.iter()
                    .map(|r| TokenInfo {
                        label: r.get(0),
                        role: role_from(&r.get::<_, String>(1)),
                        created: r.get(2),
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    async fn revoke_token(&self, label: &str) -> bool {
        let Ok(client) = self.client().await else {
            return false;
        };
        client
            .execute("DELETE FROM auth_tokens WHERE label = $1", &[&label])
            .await
            .is_ok_and(|n| n > 0)
    }

    async fn list_users(&self) -> Vec<AuthUser> {
        let Ok(client) = self.client().await else {
            return Vec::new();
        };
        client
            .query(
                "SELECT username, role, projects, name, email FROM auth_users ORDER BY username",
                &[],
            )
            .await
            .map(|rows| {
                rows.iter()
                    .map(|r| AuthUser {
                        username: r.get(0),
                        role: role_from(&r.get::<_, String>(1)),
                        projects: serde_json::from_value(r.get(2)).unwrap_or_default(),
                        name: r.get(3),
                        email: r.get(4),
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    async fn create_user(&self, username: &str, password: &str, role: AuthRole) -> bool {
        if username.trim().is_empty() || password.is_empty() {
            return false;
        }
        let Ok(hash) = hash_password(password) else {
            return false;
        };
        let Ok(client) = self.client().await else {
            return false;
        };
        client
            .execute(
                // An epoch from the clock keeps sessions of a deleted account
                // from fitting a new one of the same name.
                "INSERT INTO auth_users (username, hash, role, epoch)
                 VALUES ($1, $2, $3, (extract(epoch FROM clock_timestamp()) * 1000000)::BIGINT)
                 ON CONFLICT (username) DO NOTHING",
                &[&username, &hash, &role_str(role)],
            )
            .await
            .is_ok_and(|n| n > 0)
    }

    async fn update_user(
        &self,
        username: &str,
        name: &str,
        email: &str,
        role: Option<AuthRole>,
    ) -> bool {
        let Ok(client) = self.client().await else {
            return false;
        };
        let name = name.trim();
        let email = email.trim();
        let n = match role {
            Some(r) => client
                .execute(
                    "UPDATE auth_users SET name = $2, email = $3, role = $4 WHERE username = $1",
                    &[&username, &name, &email, &role_str(r)],
                )
                .await,
            None => {
                client
                    .execute(
                        "UPDATE auth_users SET name = $2, email = $3 WHERE username = $1",
                        &[&username, &name, &email],
                    )
                    .await
            }
        };
        n.is_ok_and(|rows| rows > 0)
    }

    async fn set_password(&self, username: &str, password: &str) -> bool {
        if password.is_empty() {
            return false;
        }
        let Ok(hash) = hash_password(password) else {
            return false;
        };
        let Ok(client) = self.client().await else {
            return false;
        };
        let changed = client
            .execute(
                "UPDATE auth_users SET hash = $2, epoch = epoch + 1 WHERE username = $1",
                &[&username, &hash],
            )
            .await
            .is_ok_and(|rows| rows > 0);
        self.drop_cached_sessions_of(username);
        changed
    }

    async fn set_locked(&self, username: &str, locked: bool) -> bool {
        let Ok(client) = self.client().await else {
            return false;
        };
        if locked && self.is_last_admin(&client, username).await {
            return false;
        }
        let changed = client
            .execute(
                "UPDATE auth_users SET locked = $2, epoch = epoch + 1 WHERE username = $1",
                &[&username, &locked],
            )
            .await
            .is_ok_and(|rows| rows > 0);
        self.drop_cached_sessions_of(username);
        changed
    }

    async fn locked_users(&self) -> Vec<String> {
        let Ok(client) = self.client().await else {
            return Vec::new();
        };
        client
            .query("SELECT username FROM auth_users WHERE locked", &[])
            .await
            .map(|rows| rows.iter().map(|r| r.get(0)).collect())
            .unwrap_or_default()
    }

    async fn delete_user(&self, username: &str) -> bool {
        let Ok(client) = self.client().await else {
            return false;
        };
        if self.is_last_admin(&client, username).await {
            return false;
        }
        // The tokens go in the same statement: left behind, they would belong
        // to whoever takes the name next.
        let deleted = client
            .query_one(
                "WITH gone AS (DELETE FROM auth_users WHERE username = $1 RETURNING username),
                      tokens AS (DELETE FROM auth_tokens WHERE owner IN (SELECT username FROM gone))
                 SELECT EXISTS (SELECT 1 FROM gone)",
                &[&username],
            )
            .await
            .is_ok_and(|row| row.get(0));
        self.drop_cached_sessions_of(username);
        deleted
    }

    async fn assign_project(&self, username: &str, pid: &str) -> bool {
        let Ok(client) = self.client().await else {
            return false;
        };
        // Append pid to the projects array if not already present (idempotent).
        client
            .execute(
                "UPDATE auth_users
                 SET projects = projects || to_jsonb($2::text)
                 WHERE username = $1 AND NOT projects @> to_jsonb($2::text)",
                &[&username, &pid],
            )
            .await
            .is_ok()
            && client
                .query_opt("SELECT 1 FROM auth_users WHERE username = $1", &[&username])
                .await
                .ok()
                .flatten()
                .is_some()
    }

    async fn unassign_project(&self, username: &str, pid: &str) -> bool {
        let Ok(client) = self.client().await else {
            return false;
        };
        client
            .execute(
                "UPDATE auth_users
                 SET projects = projects - $2
                 WHERE username = $1 AND projects @> to_jsonb($2::text)",
                &[&username, &pid],
            )
            .await
            .is_ok_and(|n| n > 0)
    }

    async fn enroll_2fa(&self, username: &str) -> Option<(String, String)> {
        let client = self.client().await.ok()?;
        client
            .query_opt("SELECT 1 FROM auth_users WHERE username = $1", &[&username])
            .await
            .ok()
            .flatten()?;
        let secret = crate::totp::generate_secret();
        let uri = crate::totp::provisioning_uri(&secret, username, "CoXAgent");
        if let Ok(mut p) = self.pending_2fa.lock() {
            p.insert(username.to_owned(), secret.clone());
        }
        Some((secret, uri))
    }

    async fn enable_2fa(&self, username: &str, code: &str) -> bool {
        let secret = match self.pending_2fa.lock() {
            Ok(p) => p.get(username).cloned(),
            Err(_) => None,
        };
        let Some(secret) = secret else {
            return false;
        };
        if !crate::totp::verify(&secret, code, unix_now()) {
            return false;
        }
        let Ok(client) = self.client().await else {
            return false;
        };
        let ok = client
            .execute(
                "UPDATE auth_users SET totp_secret = $2 WHERE username = $1",
                &[&username, &secret],
            )
            .await
            .is_ok_and(|n| n > 0);
        if ok {
            if let Ok(mut p) = self.pending_2fa.lock() {
                p.remove(username);
            }
        }
        ok
    }

    async fn disable_2fa(&self, username: &str) -> bool {
        let Ok(client) = self.client().await else {
            return false;
        };
        client
            .execute(
                "UPDATE auth_users SET totp_secret = NULL WHERE username = $1 AND totp_secret IS NOT NULL",
                &[&username],
            )
            .await
            .is_ok_and(|n| n > 0)
    }

    async fn has_2fa(&self, username: &str) -> bool {
        let Ok(client) = self.client().await else {
            return false;
        };
        client
            .query_opt(
                "SELECT 1 FROM auth_users WHERE username = $1 AND totp_secret IS NOT NULL",
                &[&username],
            )
            .await
            .ok()
            .flatten()
            .is_some()
    }
}
