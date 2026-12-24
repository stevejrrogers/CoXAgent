//! Copies every audit record to a JSON-lines file, the format log collectors
//! (Splunk, Elastic, Fluent Bit, Vector) tail without a custom integration.
//! The wrapped sink stays the source of truth for reading and verifying.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use async_trait::async_trait;
use coxagent_application::ports::outbound::{AuditPort, AuditRecord, AuditVerification};
use coxagent_application::PortError;
use tokio::fs::{File, OpenOptions};
use tokio::io::AsyncWriteExt as _;
use tokio::sync::Mutex;

pub struct StreamingAuditSink {
    inner: Arc<dyn AuditPort>,
    path: PathBuf,
    /// Serializes writers, so two records never share a line.
    write: Mutex<()>,
}

impl StreamingAuditSink {
    /// `inner`, streaming to `COXAGENT_AUDIT_STREAM_FILE` when that is set.
    ///
    /// # Errors
    /// See [`Self::open`].
    pub async fn from_env(inner: Arc<dyn AuditPort>) -> std::io::Result<Arc<dyn AuditPort>> {
        match std::env::var("COXAGENT_AUDIT_STREAM_FILE") {
            Ok(path) if !path.trim().is_empty() => {
                let path = PathBuf::from(path.trim());
                tracing::info!("audit stream: {}", path.display());
                Ok(Arc::new(Self::open(inner, &path).await?))
            }
            _ => Ok(inner),
        }
    }

    /// # Errors
    /// When the file cannot be opened for appending: a hub told to stream its
    /// audit trail must not start without it.
    pub async fn open(inner: Arc<dyn AuditPort>, path: &Path) -> std::io::Result<Self> {
        open_append(path).await.map_err(|e| {
            let what = format!("audit stream {}: {e}", path.display());
            std::io::Error::new(e.kind(), what)
        })?;
        Ok(Self {
            inner,
            path: path.to_path_buf(),
            write: Mutex::new(()),
        })
    }

    async fn append(&self, entry: &AuditRecord) -> std::io::Result<()> {
        let mut line = serde_json::to_vec(entry)?;
        line.push(b'\n');
        let _guard = self.write.lock().await;
        // Reopened per record, so log rotation needs no signal.
        let mut file = open_append(&self.path).await?;
        file.write_all(&line).await?;
        file.flush().await
    }
}

async fn open_append(path: &Path) -> std::io::Result<File> {
    let mut options = OpenOptions::new();
    options.create(true).append(true);
    #[cfg(unix)]
    options.mode(0o600);
    options.open(path).await
}

#[async_trait]
impl AuditPort for StreamingAuditSink {
    async fn record(&self, entry: AuditRecord) {
        if let Err(e) = self.append(&entry).await {
            tracing::error!("audit stream {}: {e}", self.path.display());
        }
        self.inner.record(entry).await;
    }

    async fn recent(&self, limit: usize) -> Result<Vec<AuditRecord>, PortError> {
        self.inner.recent(limit).await
    }

    async fn verify(&self) -> Result<AuditVerification, PortError> {
        self.inner.verify().await
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use crate::MemoryAuditSink;

    fn entry(action: &str) -> AuditRecord {
        AuditRecord {
            at: "2026-12-24T00:00:00Z".into(),
            user: "ada".into(),
            action: action.into(),
            status: 200,
        }
    }

    #[tokio::test]
    async fn records_are_streamed_one_per_line_and_still_reach_the_sink() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("audit.jsonl");
        let inner: Arc<dyn AuditPort> = Arc::new(MemoryAuditSink::default());
        let sink = StreamingAuditSink::open(inner, &path).await.unwrap();
        sink.record(entry("login")).await;
        // A rotated-away file is simply recreated.
        let first = std::fs::read_to_string(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        sink.record(entry("line\nbreak")).await;
        let second = std::fs::read_to_string(&path).unwrap();

        for (text, action) in [(first, "login"), (second, "line\nbreak")] {
            assert_eq!(text.lines().count(), 1);
            let got: AuditRecord = serde_json::from_str(&text).unwrap();
            assert_eq!(got.action, action);
        }
        assert_eq!(sink.recent(10).await.unwrap().len(), 2);
    }

    #[tokio::test]
    async fn an_unwritable_path_is_refused_at_start() {
        let dir = tempfile::tempdir().unwrap();
        let inner: Arc<dyn AuditPort> = Arc::new(MemoryAuditSink::default());
        let path = dir.path().join("missing/audit.jsonl");
        let refused = StreamingAuditSink::open(inner, &path).await.err().unwrap();
        assert!(refused.to_string().contains("missing/audit.jsonl"));
    }
}
