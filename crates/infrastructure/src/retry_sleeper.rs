//! Tokio-backed [`SleeperPort`] adapter (CXA-F493).
//!
//! The only production implementation of the retry wait port. Sleeping here
//! keeps the domain/application retry core deterministic and testable; tests
//! inject `FakeSleeper` instead. Infallible by contract, exactly like
//! `tokio::time::sleep`.

use std::time::Duration;

use async_trait::async_trait;
use coxagent_application::ports::outbound::SleeperPort;

#[derive(Debug, Clone, Copy, Default)]
pub struct TokioSleeper;

impl TokioSleeper {
    #[must_use]
    pub const fn new() -> Self {
        Self
    }
}

#[async_trait]
impl SleeperPort for TokioSleeper {
    async fn sleep_ms(&self, ms: u64) {
        if ms == 0 {
            return;
        }
        tokio::time::sleep(Duration::from_millis(ms)).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn sleeps_for_the_requested_duration_without_real_waiting() {
        let sleeper = TokioSleeper::new();
        let started = tokio::time::Instant::now();
        sleeper.sleep_ms(2_500).await;
        assert_eq!(started.elapsed(), Duration::from_millis(2_500));
    }

    #[tokio::test]
    async fn zero_ms_is_a_no_op() {
        TokioSleeper.sleep_ms(0).await;
    }
}
