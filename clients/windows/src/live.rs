//! Local live-mode and reconnect state types.
//!
//! This file contains state and policy only. It performs no networking,
//! process restart, audio capture, credential lookup, or persistence. A
//! caller owns the transport and applies the returned retry decision.

use std::time::Duration;

/// User-visible phase of a local live session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LivePhase {
    Idle,
    Listening,
    Transcribing,
    Working,
    Paused,
    Reconnecting,
    Error,
    Stopped,
}

/// A bounded, non-secret reason for a reconnect attempt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReconnectFailure {
    BrainUnavailable,
    CaptureDeviceLost,
    TransportClosed,
    Unknown,
}

/// Decision produced after a failed live connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReconnectDecision {
    Retry { attempt: u32, delay: Duration },
    Exhausted,
}

/// Exponential backoff policy with a hard retry bound.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReconnectPolicy {
    pub max_attempts: u32,
    pub initial_delay: Duration,
    pub max_delay: Duration,
}

impl Default for ReconnectPolicy {
    fn default() -> Self {
        Self {
            max_attempts: 5,
            initial_delay: Duration::from_millis(250),
            max_delay: Duration::from_secs(8),
        }
    }
}

impl ReconnectPolicy {
    pub fn validate(self) -> Result<Self, &'static str> {
        if self.max_attempts == 0 {
            return Err("reconnect max_attempts must be greater than zero");
        }
        if self.initial_delay.is_zero() {
            return Err("reconnect initial_delay must be greater than zero");
        }
        if self.max_delay < self.initial_delay {
            return Err("reconnect max_delay must not be below initial_delay");
        }
        Ok(self)
    }

    fn delay_for(self, attempt: u32) -> Duration {
        let exponent = attempt.saturating_sub(1).min(31);
        let multiplier = 1u32 << exponent;
        self.initial_delay
            .checked_mul(multiplier)
            .unwrap_or(self.max_delay)
            .min(self.max_delay)
    }
}

/// Mutable reconnect state that is safe to expose to a UI.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ReconnectState {
    pub attempts: u32,
    pub last_failure: Option<ReconnectFailure>,
    pub next_delay: Option<Duration>,
}

impl ReconnectState {
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    pub fn record_failure(
        &mut self,
        failure: ReconnectFailure,
        policy: ReconnectPolicy,
    ) -> Result<ReconnectDecision, &'static str> {
        let policy = policy.validate()?;
        self.last_failure = Some(failure);
        if self.attempts >= policy.max_attempts {
            self.next_delay = None;
            return Ok(ReconnectDecision::Exhausted);
        }

        self.attempts += 1;
        let delay = policy.delay_for(self.attempts);
        self.next_delay = Some(delay);
        Ok(ReconnectDecision::Retry {
            attempt: self.attempts,
            delay,
        })
    }
}

/// Complete live state carried by a coordinator.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiveState {
    pub phase: LivePhase,
    pub reconnect: ReconnectState,
}

impl Default for LiveState {
    fn default() -> Self {
        Self {
            phase: LivePhase::Idle,
            reconnect: ReconnectState::default(),
        }
    }
}

impl LiveState {
    pub fn transition(&mut self, phase: LivePhase) {
        self.phase = phase;
        if !matches!(phase, LivePhase::Reconnecting) {
            self.reconnect.reset();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{LivePhase, LiveState, ReconnectDecision, ReconnectFailure, ReconnectPolicy, ReconnectState};
    use std::time::Duration;

    #[test]
    fn reconnect_is_bounded_and_uses_exponential_backoff() {
        let policy = ReconnectPolicy {
            max_attempts: 3,
            initial_delay: Duration::from_millis(100),
            max_delay: Duration::from_millis(250),
        };
        let mut state = ReconnectState::default();
        assert_eq!(
            state.record_failure(ReconnectFailure::BrainUnavailable, policy),
            Ok(ReconnectDecision::Retry {
                attempt: 1,
                delay: Duration::from_millis(100)
            })
        );
        assert_eq!(
            state.record_failure(ReconnectFailure::TransportClosed, policy),
            Ok(ReconnectDecision::Retry {
                attempt: 2,
                delay: Duration::from_millis(200)
            })
        );
        assert_eq!(
            state.record_failure(ReconnectFailure::Unknown, policy),
            Ok(ReconnectDecision::Retry {
                attempt: 3,
                delay: Duration::from_millis(250)
            })
        );
        assert_eq!(
            state.record_failure(ReconnectFailure::Unknown, policy),
            Ok(ReconnectDecision::Exhausted)
        );
        assert_eq!(state.attempts, 3);
    }

    #[test]
    fn invalid_policies_fail_closed() {
        assert!(
            ReconnectPolicy {
                max_attempts: 0,
                ..Default::default()
            }
            .validate()
            .is_err()
        );
        assert!(
            ReconnectPolicy {
                initial_delay: Duration::ZERO,
                ..Default::default()
            }
            .validate()
            .is_err()
        );
        assert!(
            ReconnectPolicy {
                initial_delay: Duration::from_secs(2),
                max_delay: Duration::from_secs(1),
                ..Default::default()
            }
            .validate()
            .is_err()
        );
    }

    #[test]
    fn leaving_reconnect_clears_retry_diagnostics() {
        let mut live = LiveState::default();
        live.transition(LivePhase::Reconnecting);
        let _ = live
            .reconnect
            .record_failure(ReconnectFailure::CaptureDeviceLost, ReconnectPolicy::default());
        assert!(live.reconnect.last_failure.is_some());
        live.transition(LivePhase::Listening);
        assert_eq!(live.reconnect, ReconnectState::default());
    }
}
