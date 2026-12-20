//! `SecretStorePort` — the boundary over OS-level secret storage (COX-F208).
//! BYOK provider keys must never rest in plaintext app storage; the adapter
//! puts the secret material into the operating system's keychain and the app
//! keeps only an opaque reference. The Null implementation stores nothing and
//! resolves nothing — callers that receive it keep their previous plaintext
//! behavior, which is the documented second-class fallback for headless hosts.

use crate::error::PortError;
use async_trait::async_trait;

/// Stores and retrieves named secrets in the platform's secure store.
#[async_trait]
pub trait SecretStorePort: Send + Sync {
    /// Store `secret` under `name`, replacing any prior value.
    ///
    /// # Errors
    /// [`PortError`] when the platform store rejects the write.
    async fn put(&self, name: &str, secret: &str) -> Result<(), PortError>;

    /// Fetch the secret stored under `name` (`Ok(None)` when absent).
    ///
    /// # Errors
    /// [`PortError`] when the platform store fails (not for a missing entry).
    async fn get(&self, name: &str) -> Result<Option<String>, PortError>;

    /// Remove the secret under `name`. Removing a missing entry is `Ok`.
    ///
    /// # Errors
    /// [`PortError`] when the platform store rejects the delete.
    async fn delete(&self, name: &str) -> Result<(), PortError>;
}

/// No secure store on this host: puts fail soft (report unsupported), gets
/// resolve nothing. Callers keep plaintext-at-rest behavior — second class,
/// and deliberately visible as such in the audit (COX-F208 AC).
pub struct NullSecretStore;

#[async_trait]
impl SecretStorePort for NullSecretStore {
    async fn put(&self, _name: &str, _secret: &str) -> Result<(), PortError> {
        Err(PortError::Backend(
            "no OS secret store on this host".to_owned(),
        ))
    }

    async fn get(&self, _name: &str) -> Result<Option<String>, PortError> {
        Ok(None)
    }

    async fn delete(&self, _name: &str) -> Result<(), PortError> {
        Ok(())
    }
}
