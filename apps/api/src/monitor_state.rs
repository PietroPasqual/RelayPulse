//! Pure anti-flapping monitor state machine (spec sections 4.2, 4.3). No I/O.

use std::fmt;
use std::str::FromStr;

use thiserror::Error;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("unknown monitor state value: {0}")]
pub struct ParseError(pub String);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MonitorStatus {
    Pending,
    Up,
    Degraded,
    Down,
    Paused,
}

impl MonitorStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            MonitorStatus::Pending => "pending",
            MonitorStatus::Up => "up",
            MonitorStatus::Degraded => "degraded",
            MonitorStatus::Down => "down",
            MonitorStatus::Paused => "paused",
        }
    }
}

impl fmt::Display for MonitorStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for MonitorStatus {
    type Err = ParseError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "pending" => Ok(MonitorStatus::Pending),
            "up" => Ok(MonitorStatus::Up),
            "degraded" => Ok(MonitorStatus::Degraded),
            "down" => Ok(MonitorStatus::Down),
            "paused" => Ok(MonitorStatus::Paused),
            other => Err(ParseError(other.to_string())),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Outcome {
    Up,
    Degraded,
    Fail,
    BlockedSsrf,
}

impl Outcome {
    pub fn as_str(&self) -> &'static str {
        match self {
            Outcome::Up => "up",
            Outcome::Degraded => "degraded",
            Outcome::Fail => "fail",
            Outcome::BlockedSsrf => "blocked_ssrf",
        }
    }
}

impl fmt::Display for Outcome {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for Outcome {
    type Err = ParseError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "up" => Ok(Outcome::Up),
            "degraded" => Ok(Outcome::Degraded),
            "fail" => Ok(Outcome::Fail),
            "blocked_ssrf" => Ok(Outcome::BlockedSsrf),
            other => Err(ParseError(other.to_string())),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MonitorState {
    pub status: MonitorStatus,
    pub consecutive_failures: u32,
    pub consecutive_successes: u32,
    pub consecutive_degraded: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Thresholds {
    pub failure: u32,
    pub recovery: u32,
    pub degraded: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Transition {
    None,
    OpenedDown,
    Recovered,
    BecameDegraded,
    RecoveredFromDegraded,
}

/// Apply a check outcome to a monitor state under the given thresholds.
///
/// Exhaustive on `(state.status, outcome)` with no wildcard arms.
pub fn apply(state: &MonitorState, outcome: Outcome, t: &Thresholds) -> (MonitorState, Transition) {
    let failure_threshold = t.failure.max(1);
    let recovery_threshold = t.recovery.max(1);
    let degraded_threshold = t.degraded.max(1);

    match (state.status, outcome) {
        (
            MonitorStatus::Paused,
            Outcome::Up | Outcome::Degraded | Outcome::Fail | Outcome::BlockedSsrf,
        ) => (*state, Transition::None),

        (
            MonitorStatus::Pending
            | MonitorStatus::Up
            | MonitorStatus::Degraded
            | MonitorStatus::Down,
            Outcome::BlockedSsrf,
        ) => (*state, Transition::None),

        (MonitorStatus::Pending | MonitorStatus::Up | MonitorStatus::Degraded, Outcome::Fail) => {
            let consecutive_failures = state.consecutive_failures.saturating_add(1);
            let (status, transition) = if consecutive_failures >= failure_threshold {
                (MonitorStatus::Down, Transition::OpenedDown)
            } else {
                (state.status, Transition::None)
            };
            (
                MonitorState {
                    status,
                    consecutive_failures,
                    consecutive_successes: 0,
                    consecutive_degraded: 0,
                },
                transition,
            )
        }

        (MonitorStatus::Down, Outcome::Fail) => (
            MonitorState {
                status: MonitorStatus::Down,
                consecutive_failures: state.consecutive_failures.saturating_add(1),
                consecutive_successes: 0,
                consecutive_degraded: 0,
            },
            Transition::None,
        ),

        (MonitorStatus::Pending | MonitorStatus::Up, Outcome::Up) => (
            MonitorState {
                status: MonitorStatus::Up,
                consecutive_failures: 0,
                consecutive_successes: state.consecutive_successes.saturating_add(1),
                consecutive_degraded: 0,
            },
            Transition::None,
        ),

        (MonitorStatus::Degraded, Outcome::Up) => (
            MonitorState {
                status: MonitorStatus::Up,
                consecutive_failures: 0,
                consecutive_successes: state.consecutive_successes.saturating_add(1),
                consecutive_degraded: 0,
            },
            Transition::RecoveredFromDegraded,
        ),

        (MonitorStatus::Pending, Outcome::Degraded) => {
            let consecutive_degraded = state.consecutive_degraded.saturating_add(1);
            let status = if consecutive_degraded >= degraded_threshold {
                MonitorStatus::Degraded
            } else {
                MonitorStatus::Up
            };
            (
                MonitorState {
                    status,
                    consecutive_failures: 0,
                    consecutive_successes: state.consecutive_successes.saturating_add(1),
                    consecutive_degraded,
                },
                Transition::None,
            )
        }

        (MonitorStatus::Up, Outcome::Degraded) => {
            let consecutive_degraded = state.consecutive_degraded.saturating_add(1);
            let (status, transition) = if consecutive_degraded >= degraded_threshold {
                (MonitorStatus::Degraded, Transition::BecameDegraded)
            } else {
                (MonitorStatus::Up, Transition::None)
            };
            (
                MonitorState {
                    status,
                    consecutive_failures: 0,
                    consecutive_successes: state.consecutive_successes.saturating_add(1),
                    consecutive_degraded,
                },
                transition,
            )
        }

        (MonitorStatus::Degraded, Outcome::Degraded) => (
            MonitorState {
                status: MonitorStatus::Degraded,
                consecutive_failures: 0,
                consecutive_successes: state.consecutive_successes.saturating_add(1),
                consecutive_degraded: state.consecutive_degraded.saturating_add(1),
            },
            Transition::None,
        ),

        (MonitorStatus::Down, Outcome::Up) => {
            let consecutive_successes = state.consecutive_successes.saturating_add(1);
            let (status, transition) = if consecutive_successes >= recovery_threshold {
                (MonitorStatus::Up, Transition::Recovered)
            } else {
                (MonitorStatus::Down, Transition::None)
            };
            (
                MonitorState {
                    status,
                    consecutive_failures: 0,
                    consecutive_successes,
                    consecutive_degraded: 0,
                },
                transition,
            )
        }

        (MonitorStatus::Down, Outcome::Degraded) => {
            let consecutive_successes = state.consecutive_successes.saturating_add(1);
            let (status, consecutive_degraded, transition) =
                if consecutive_successes >= recovery_threshold {
                    (MonitorStatus::Up, 1, Transition::Recovered)
                } else {
                    (MonitorStatus::Down, 0, Transition::None)
                };
            (
                MonitorState {
                    status,
                    consecutive_failures: 0,
                    consecutive_successes,
                    consecutive_degraded,
                },
                transition,
            )
        }
    }
}

/// Resume a monitor, resetting status to `Pending` and all counters to zero.
pub fn resume(_state: &MonitorState) -> MonitorState {
    MonitorState {
        status: MonitorStatus::Pending,
        consecutive_failures: 0,
        consecutive_successes: 0,
        consecutive_degraded: 0,
    }
}
