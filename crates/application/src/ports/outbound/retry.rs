//! Outbound port for retry waiting (CXA-F493).
//!
//! The application retry loop decides *whether* and *how long* to wait via the
//! pure domain [`RetryPolicy`](coxagent_domain::upload_retry::RetryPolicy);
//! actually waiting is IO and lives behind this port. Production wiring uses a
//! Tokio-backed adapter; tests use a fake that records waits without real
//! time. Attempt count is caller-provided for the same reason: the use case is
//! deterministic given its inputs.

use std::sync::{Mutex, MutexGuard, PoisonError};

use async_trait::async_trait;

#[async_trait]
pub trait SleeperPort: Send + Sync {
    /// Wait for `ms` milliseconds. Infallible by contract, matching a timer
    /// adapter: a cancelled timer simply wakes early and the retry proceeds.
    async fn sleep_ms(&self, ms: u64);
}

/// Test adapter: records every requested wait and returns immediately. Never
/// used in production; lives beside the port so every consumer's tests can
/// prove "no real sleeping" and inspect the exact backoff sequence.
#[derive(Debug, Default)]
pub struct FakeSleeper {
    waits_ms: Mutex<Vec<u64>>,
}

impl FakeSleeper {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    fn lock_waits(&self) -> MutexGuard<'_, Vec<u64>> {
        // A poisoned lock only means another test panicked while recording;
        // the recorded waits are still valid observations.
        self.waits_ms.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Snapshot of waits requested so far, in order.
    #[must_use]
    pub fn waits_ms(&self) -> Vec<u64> {
        self.lock_waits().clone()
    }

    /// Total virtual time waited.
    #[must_use]
    pub fn total_waited_ms(&self) -> u64 {
        self.waits_ms()
            .into_iter()
            .fold(0u64, u64::saturating_add)
    }
}

#[async_trait]
impl SleeperPort for FakeSleeper {
    async fn sleep_ms(&self, ms: u64) {
        self.lock_waits().push(ms);
    }
}
