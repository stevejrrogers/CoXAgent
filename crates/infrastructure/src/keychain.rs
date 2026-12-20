//! macOS Keychain adapter for [`SecretStorePort`] (COX-F208), via the system
//! `/usr/bin/security` CLI — no extra crate dependency, and Keychain access
//! control stays with the OS. Secrets live as generic passwords under one
//! service name; the account field carries the caller's secret name.

use async_trait::async_trait;
use coxagent_application::error::PortError;
use coxagent_application::ports::outbound::SecretStorePort;

/// Service label every CoXAgent secret is filed under in the Keychain.
const SERVICE: &str = "CoXAgent-BYOK";

/// Generic-password store backed by the login keychain.
pub struct MacKeychain;

impl MacKeychain {
    /// The adapter for this host: the real Keychain on macOS, `None` elsewhere
    /// (callers fall back to [`NullSecretStore`]'s documented behavior).
    #[must_use]
    pub fn for_host() -> Option<Self> {
        if cfg!(target_os = "macos") {
            Some(Self)
        } else {
            None
        }
    }

    async fn run(args: Vec<String>) -> Result<std::process::Output, PortError> {
        tokio::process::Command::new("/usr/bin/security")
            .args(&args)
            .stdin(std::process::Stdio::null())
            .output()
            .await
            .map_err(|e| PortError::Backend(format!("security CLI: {e}")))
    }
}

#[async_trait]
impl SecretStorePort for MacKeychain {
    async fn put(&self, name: &str, secret: &str) -> Result<(), PortError> {
        // -U updates in place when the item already exists. The secret rides
        // argv here, which is process-local and short-lived; the alternative
        // (interactive stdin) is not scriptable for add-generic-password.
        let out = Self::run(vec![
            "add-generic-password".into(),
            "-U".into(),
            "-s".into(),
            SERVICE.into(),
            "-a".into(),
            name.into(),
            "-w".into(),
            secret.into(),
        ])
        .await?;
        if out.status.success() {
            Ok(())
        } else {
            Err(PortError::Backend(format!(
                "keychain write refused: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            )))
        }
    }

    async fn get(&self, name: &str) -> Result<Option<String>, PortError> {
        let out = Self::run(vec![
            "find-generic-password".into(),
            "-s".into(),
            SERVICE.into(),
            "-a".into(),
            name.into(),
            "-w".into(),
        ])
        .await?;
        if out.status.success() {
            let secret = String::from_utf8_lossy(&out.stdout).trim_end().to_owned();
            Ok((!secret.is_empty()).then_some(secret))
        } else {
            // Exit 44 (errSecItemNotFound) — absence, not failure.
            Ok(None)
        }
    }

    async fn delete(&self, name: &str) -> Result<(), PortError> {
        let _ = Self::run(vec![
            "delete-generic-password".into(),
            "-s".into(),
            SERVICE.into(),
            "-a".into(),
            name.into(),
        ])
        .await?;
        Ok(())
    }
}
