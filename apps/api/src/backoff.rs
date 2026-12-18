use std::time::Duration;

use rand::Rng;

pub const MAX_ATTEMPTS: u32 = 7;

/// Returns the retry delay for `attempt_number` (1..=6) with ±20% jitter
/// controlled by `jitter_factor` clamped to `[-1.0, 1.0]`.
/// Returns `None` for `attempt_number == 0` or `>= MAX_ATTEMPTS` (DLQ).
pub fn next_delay(attempt_number: u32, jitter_factor: f64) -> Option<Duration> {
    let base_secs: f64 = match attempt_number {
        1 => 10.0,
        2 => 30.0,
        3 => 120.0,
        4 => 600.0,
        5 => 3600.0,
        6 => 21600.0,
        _ => return None,
    };

    let factor = if jitter_factor.is_nan() {
        0.0
    } else {
        jitter_factor.clamp(-1.0, 1.0)
    };
    let delay_secs = base_secs * (1.0 + 0.2 * factor);
    Some(Duration::from_secs_f64(delay_secs))
}

/// Returns the retry delay for `attempt_number` with uniform random jitter in `[-1.0, 1.0]`.
pub fn next_delay_random(attempt_number: u32) -> Option<Duration> {
    let jitter = rand::thread_rng().gen_range(-1.0..=1.0);
    next_delay(attempt_number, jitter)
}
