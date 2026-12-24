//! Login sessions of [`SqlAuthService`]: an in-memory cache in front of the
//! durable copy, which is Redis (native TTL) when configured and the
//! `auth_sessions` table otherwise.
//!
//! A session carries the account's `epoch` from when it was opened. The account
//! moves to the next epoch when its password changes or it is locked, and every
//! session of the old one stops working on every hub at its next request —
//! nothing has to find and delete them.

use std::time::{Duration, Instant};

use coxagent_application::auth::SessionInfo;
use coxagent_application::session_policy::session_lifetime;

use super::SqlAuthService;
use crate::auth::{mint_token, now_rfc3339, unix_now};

/// One cached session and its deadline on this process's clock.
pub(super) struct Session {
    rec: SessionRec,
    deadline: Instant,
}

/// The durable session record.
#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub(super) struct SessionRec {
    pub(super) username: String,
    role: String,
    #[serde(default)]
    label: String,
    #[serde(default)]
    at: String,
    /// Wall-clock expiry (unix secs) — lets a restart rebuild the deadline even
    /// though Redis also auto-expires the key.
    expires: u64,
    /// The account's epoch when the session was opened.
    #[serde(default)]
    pub(super) epoch: i64,
}

impl SessionRec {
    /// From a row of `username, role, expires, label, at, epoch`.
    fn from_row(row: &tokio_postgres::Row) -> Self {
        Self {
            username: row.get(0),
            role: row.get(1),
            expires: u64::try_from(row.get::<_, i64>(2)).unwrap_or(0),
            label: row.get(3),
            at: row.get(4),
            epoch: row.get(5),
        }
    }
}

/// Redis key for one session token.
fn session_key(token: &str) -> String {
    format!("cox:auth:session:{token}")
}

fn unix_now_i64() -> i64 {
    i64::try_from(unix_now()).unwrap_or(i64::MAX)
}

impl SqlAuthService {
    /// Open a session for an account that proved who it is. `None` when the
    /// account does not exist or is locked.
    pub(super) async fn open_session(&self, username: &str) -> Option<String> {
        let row = self
            .client()
            .await
            .ok()?
            .query_opt(
                "SELECT role, epoch FROM auth_users WHERE username = $1 AND NOT locked",
                &[&username],
            )
            .await
            .ok()
            .flatten()?;
        let token = mint_token();
        let rec = SessionRec {
            username: username.to_owned(),
            role: row.get(0),
            label: String::new(),
            at: now_rfc3339(),
            expires: unix_now() + session_lifetime().as_secs(),
            epoch: row.get(1),
        };
        // Durable first, so a crash right after login still leaves a session a
        // restart can restore.
        self.persist_session(&token, &rec).await;
        self.cache_session(token.clone(), rec);
        Some(token)
    }

    fn cache_session(&self, token: String, rec: SessionRec) {
        let remaining = Duration::from_secs(rec.expires.saturating_sub(unix_now()));
        let deadline = Instant::now() + remaining;
        if let Ok(mut sessions) = self.sessions.lock() {
            sessions.insert(token, Session { rec, deadline });
        }
    }

    /// The live session behind `token`: from the cache, else from the shared
    /// store, because a peer hub may have opened it after this one started.
    pub(super) async fn session(&self, token: &str) -> Option<SessionRec> {
        if let Some(rec) = self.cached_session(token) {
            return Some(rec);
        }
        let rec = self.stored_session(token).await?;
        self.cache_session(token.to_owned(), rec.clone());
        Some(rec)
    }

    fn cached_session(&self, token: &str) -> Option<SessionRec> {
        let mut sessions = self.sessions.lock().ok()?;
        let session = sessions.get(token)?;
        if session.deadline <= Instant::now() {
            sessions.remove(token);
            return None;
        }
        Some(session.rec.clone())
    }

    async fn stored_session(&self, token: &str) -> Option<SessionRec> {
        if self.redis.is_some() {
            let mut c = self.redis_conn().await?;
            let js = redis::cmd("GET")
                .arg(session_key(token))
                .query_async::<Option<String>>(&mut c)
                .await
                .ok()??;
            return serde_json::from_str::<SessionRec>(&js)
                .ok()
                .filter(|rec| rec.expires > unix_now());
        }
        self.client()
            .await
            .ok()?
            .query_opt(
                "SELECT username, role, expires, label, at, epoch FROM auth_sessions
                 WHERE token = $1 AND expires > $2",
                &[&token, &unix_now_i64()],
            )
            .await
            .ok()?
            .map(|row| SessionRec::from_row(&row))
    }

    /// Restore live sessions into the in-memory cache. Must be called after any
    /// `with_redis`, so the correct backend is queried.
    pub async fn restore_sessions(&self) {
        let (from, restored) = if self.redis.is_some() {
            ("Redis", self.load_sessions_redis().await)
        } else {
            ("Postgres", self.load_sessions_postgres().await)
        };
        if let Some(n) = restored {
            tracing::info!("auth: restored {n} session(s) from {from}");
        } else {
            tracing::warn!("auth: could not read the sessions kept in {from}");
        }
    }

    async fn load_sessions_postgres(&self) -> Option<usize> {
        let client = self.client().await.ok()?;
        let now = unix_now_i64();
        let _ = client
            .execute("DELETE FROM auth_sessions WHERE expires <= $1", &[&now])
            .await;
        let rows = client
            .query(
                "SELECT username, role, expires, label, at, epoch, token FROM auth_sessions
                 WHERE expires > $1",
                &[&now],
            )
            .await
            .ok()?;
        for row in &rows {
            self.cache_session(row.get(6), SessionRec::from_row(row));
        }
        Some(rows.len())
    }

    /// Redis's native TTL means only non-expired keys still exist.
    async fn load_sessions_redis(&self) -> Option<usize> {
        let mut c = self.redis_conn().await?;
        let mut keys: Vec<String> = Vec::new();
        let mut cursor = 0u64;
        loop {
            let (next, batch) = redis::cmd("SCAN")
                .arg(cursor)
                .arg("MATCH")
                .arg(session_key("*"))
                .arg("COUNT")
                .arg(200)
                .query_async::<(u64, Vec<String>)>(&mut c)
                .await
                .ok()?;
            keys.extend(batch);
            cursor = next;
            if cursor == 0 {
                break;
            }
        }
        if keys.is_empty() {
            return Some(0);
        }
        let vals = redis::cmd("MGET")
            .arg(&keys)
            .query_async::<Vec<Option<String>>>(&mut c)
            .await
            .ok()?;
        let mut restored = 0usize;
        for (key, val) in keys.iter().zip(vals) {
            let Some(rec) = val.and_then(|s| serde_json::from_str(&s).ok()) else {
                continue;
            };
            self.cache_session(key.rsplit(':').next().unwrap_or(key).to_owned(), rec);
            restored += 1;
        }
        Some(restored)
    }

    /// Best-effort write of one session to the durable store.
    async fn persist_session(&self, token: &str, rec: &SessionRec) {
        if let Some(mut c) = self.redis_conn().await {
            let ttl_ms = u64::try_from(session_lifetime().as_millis()).unwrap_or(u64::MAX);
            let _ = redis::cmd("SET")
                .arg(session_key(token))
                .arg(serde_json::to_string(rec).unwrap_or_default())
                .arg("PX")
                .arg(ttl_ms)
                .query_async::<()>(&mut c)
                .await;
            return;
        }
        let Ok(client) = self.client().await else {
            return;
        };
        let expires = i64::try_from(rec.expires).unwrap_or(i64::MAX);
        let _ = client
            .execute(
                "INSERT INTO auth_sessions (token, username, role, expires, label, at, epoch)
                 VALUES ($1, $2, $3, $4, $5, $6, $7)
                 ON CONFLICT (token) DO UPDATE SET expires = EXCLUDED.expires",
                &[
                    &token,
                    &rec.username,
                    &rec.role,
                    &expires,
                    &rec.label,
                    &rec.at,
                    &rec.epoch,
                ],
            )
            .await;
    }

    /// End one session, here and in the durable store.
    pub(super) async fn close_session(&self, token: &str) {
        if let Ok(mut s) = self.sessions.lock() {
            s.remove(token);
        }
        if let Some(mut c) = self.redis_conn().await {
            let _ = redis::cmd("DEL")
                .arg(session_key(token))
                .query_async::<()>(&mut c)
                .await;
            return;
        }
        if let Ok(client) = self.client().await {
            let _ = client
                .execute("DELETE FROM auth_sessions WHERE token = $1", &[&token])
                .await;
        }
    }

    /// Drop an account's cached sessions, so its device list is right at once.
    pub(super) fn drop_cached_sessions_of(&self, username: &str) {
        if let Ok(mut s) = self.sessions.lock() {
            s.retain(|_, s| s.rec.username != username);
        }
    }

    /// Name the device a session belongs to.
    pub(super) async fn label_session(&self, token: &str, device: &str) {
        if let Ok(mut s) = self.sessions.lock() {
            if let Some(session) = s.get_mut(token) {
                device.clone_into(&mut session.rec.label);
            }
        }
        if let Some(mut c) = self.redis_conn().await {
            let Some(mut rec) = self.stored_session(token).await else {
                return;
            };
            device.clone_into(&mut rec.label);
            let _ = redis::cmd("SET")
                .arg(session_key(token))
                .arg(serde_json::to_string(&rec).unwrap_or_default())
                .arg("KEEPTTL")
                .query_async::<()>(&mut c)
                .await;
            return;
        }
        if let Ok(client) = self.client().await {
            let _ = client
                .execute(
                    "UPDATE auth_sessions SET label = $1 WHERE token = $2",
                    &[&device, &token],
                )
                .await;
        }
    }

    /// The devices `username` is signed in on, newest first.
    pub(super) fn devices_of(&self, username: &str, current_token: &str) -> Vec<SessionInfo> {
        let Ok(sessions) = self.sessions.lock() else {
            return Vec::new();
        };
        let now = Instant::now();
        let mut out: Vec<SessionInfo> = sessions
            .iter()
            .filter(|(_, s)| s.rec.username == username && s.deadline > now)
            .map(|(tok, s)| SessionInfo {
                label: if s.rec.label.is_empty() {
                    "Unknown device".to_owned()
                } else {
                    s.rec.label.clone()
                },
                at: s.rec.at.clone(),
                current: tok == current_token,
            })
            .collect();
        out.sort_by(|a, b| b.at.cmp(&a.at));
        out
    }

    async fn redis_conn(&self) -> Option<redis::aio::MultiplexedConnection> {
        self.redis
            .as_ref()?
            .get_multiplexed_async_connection()
            .await
            .ok()
    }
}
