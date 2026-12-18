use std::time::Duration;

use relaypulse_api::backoff::{next_delay, next_delay_random, MAX_ATTEMPTS};

#[test]
fn backoff_schedule_matches_spec_within_jitter_bounds() {
    assert_eq!(MAX_ATTEMPTS, 7);

    let expected_base_secs: [(u32, u64); 6] = [
        (1, 10),
        (2, 30),
        (3, 120),
        (4, 600),
        (5, 3600),
        (6, 21600),
    ];

    for (attempt, base_secs) in expected_base_secs {
        // Zero jitter -> exact base
        let exact = next_delay(attempt, 0.0).expect("attempt should yield delay");
        assert_eq!(exact, Duration::from_secs(base_secs));

        // Min jitter (-1.0) -> -20%
        let min = next_delay(attempt, -1.0).expect("attempt should yield delay");
        assert_eq!(
            min.as_secs_f64(),
            (base_secs as f64) * 0.8,
            "attempt {attempt} min jitter"
        );

        // Max jitter (+1.0) -> +20%
        let max = next_delay(attempt, 1.0).expect("attempt should yield delay");
        assert_eq!(
            max.as_secs_f64(),
            (base_secs as f64) * 1.2,
            "attempt {attempt} max jitter"
        );

        // Clamping out-of-range jitter factors
        assert_eq!(next_delay(attempt, -5.0), Some(min));
        assert_eq!(next_delay(attempt, 5.0), Some(max));

        // Random helper stays within [0.8 * base, 1.2 * base]
        for _ in 0..20 {
            let d = next_delay_random(attempt).expect("attempt should yield random delay");
            assert!(d >= min && d <= max, "attempt {attempt} random delay {d:?} out of bounds [{min:?}, {max:?}]");
        }
    }
}

#[test]
fn attempt_7_returns_none_for_dlq() {
    assert_eq!(next_delay(0, 0.0), None);
    assert_eq!(next_delay(7, 0.0), None);
    assert_eq!(next_delay(8, 0.5), None);
    assert_eq!(next_delay_random(7), None);
}
