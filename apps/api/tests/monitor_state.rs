use std::str::FromStr;

use relaypulse_api::monitor_state::{
    apply, resume, MonitorState, MonitorStatus, Outcome, Thresholds, Transition,
};

fn default_thresholds() -> Thresholds {
    Thresholds {
        failure: 2,
        recovery: 2,
        degraded: 2,
    }
}

fn state(status: MonitorStatus) -> MonitorState {
    MonitorState {
        status,
        consecutive_failures: 0,
        consecutive_successes: 0,
        consecutive_degraded: 0,
    }
}

#[test]
fn up_fail_up_never_opens() {
    let t = default_thresholds();
    let s0 = state(MonitorStatus::Up);

    let (s1, tr1) = apply(&s0, Outcome::Fail, &t);
    assert_eq!(s1.status, MonitorStatus::Up);
    assert_eq!(s1.consecutive_failures, 1);
    assert_eq!(tr1, Transition::None);

    let (s2, tr2) = apply(&s1, Outcome::Up, &t);
    assert_eq!(s2.status, MonitorStatus::Up);
    assert_eq!(s2.consecutive_failures, 0);
    assert_eq!(s2.consecutive_successes, 1);
    assert_eq!(tr2, Transition::None);
}

#[test]
fn up_fail_fail_opens_once() {
    let t = default_thresholds();
    let s0 = state(MonitorStatus::Up);

    let (s1, tr1) = apply(&s0, Outcome::Fail, &t);
    assert_eq!(s1.status, MonitorStatus::Up);
    assert_eq!(tr1, Transition::None);

    let (s2, tr2) = apply(&s1, Outcome::Fail, &t);
    assert_eq!(s2.status, MonitorStatus::Down);
    assert_eq!(s2.consecutive_failures, 2);
    assert_eq!(tr2, Transition::OpenedDown);

    let (s3, tr3) = apply(&s2, Outcome::Fail, &t);
    assert_eq!(s3.status, MonitorStatus::Down);
    assert_eq!(s3.consecutive_failures, 3);
    assert_eq!(tr3, Transition::None);
}

#[test]
fn soft_fail_keeps_previous_status() {
    let t = Thresholds {
        failure: 3,
        recovery: 2,
        degraded: 2,
    };

    for initial in [
        MonitorStatus::Pending,
        MonitorStatus::Up,
        MonitorStatus::Degraded,
    ] {
        let (s1, tr1) = apply(&state(initial), Outcome::Fail, &t);
        assert_eq!(s1.status, initial);
        assert_eq!(s1.consecutive_failures, 1);
        assert_eq!(tr1, Transition::None);

        let (s2, tr2) = apply(&s1, Outcome::Fail, &t);
        assert_eq!(s2.status, initial);
        assert_eq!(s2.consecutive_failures, 2);
        assert_eq!(tr2, Transition::None);
    }
}

#[test]
fn recovery_needs_two_successes() {
    let t = default_thresholds();
    let s0 = state(MonitorStatus::Down);

    let (s1, tr1) = apply(&s0, Outcome::Up, &t);
    assert_eq!(s1.status, MonitorStatus::Down);
    assert_eq!(s1.consecutive_successes, 1);
    assert_eq!(tr1, Transition::None);

    let (s2, tr2) = apply(&s1, Outcome::Up, &t);
    assert_eq!(s2.status, MonitorStatus::Up);
    assert_eq!(s2.consecutive_successes, 2);
    assert_eq!(tr2, Transition::Recovered);
}

#[test]
fn fail_between_successes_resets_recovery() {
    let t = default_thresholds();
    let s0 = state(MonitorStatus::Down);

    let (s1, tr1) = apply(&s0, Outcome::Up, &t);
    assert_eq!(s1.status, MonitorStatus::Down);
    assert_eq!(s1.consecutive_successes, 1);
    assert_eq!(tr1, Transition::None);

    let (s2, tr2) = apply(&s1, Outcome::Fail, &t);
    assert_eq!(s2.status, MonitorStatus::Down);
    assert_eq!(s2.consecutive_successes, 0);
    assert_eq!(s2.consecutive_failures, 1);
    assert_eq!(tr2, Transition::None);

    let (s3, tr3) = apply(&s2, Outcome::Up, &t);
    assert_eq!(s3.status, MonitorStatus::Down);
    assert_eq!(s3.consecutive_successes, 1);
    assert_eq!(tr3, Transition::None);
}

#[test]
fn degraded_needs_n_consecutive() {
    let t = default_thresholds();
    let s0 = state(MonitorStatus::Up);

    let (s1, tr1) = apply(&s0, Outcome::Degraded, &t);
    assert_eq!(s1.status, MonitorStatus::Up);
    assert_eq!(s1.consecutive_degraded, 1);
    assert_eq!(tr1, Transition::None);

    let (s2, tr2) = apply(&s1, Outcome::Degraded, &t);
    assert_eq!(s2.status, MonitorStatus::Degraded);
    assert_eq!(s2.consecutive_degraded, 2);
    assert_eq!(tr2, Transition::BecameDegraded);

    let (s3, tr3) = apply(&s2, Outcome::Degraded, &t);
    assert_eq!(s3.status, MonitorStatus::Degraded);
    assert_eq!(s3.consecutive_degraded, 3);
    assert_eq!(tr3, Transition::None);
}

#[test]
fn degraded_then_up_recovers() {
    let t = default_thresholds();
    let s0 = state(MonitorStatus::Degraded);

    let (s1, tr1) = apply(&s0, Outcome::Up, &t);
    assert_eq!(s1.status, MonitorStatus::Up);
    assert_eq!(s1.consecutive_degraded, 0);
    assert_eq!(s1.consecutive_successes, 1);
    assert_eq!(tr1, Transition::RecoveredFromDegraded);
}

#[test]
fn down_to_up_via_degraded_confirmation() {
    let t = default_thresholds();
    let s0 = state(MonitorStatus::Down);

    let (s1, tr1) = apply(&s0, Outcome::Up, &t);
    assert_eq!(s1.status, MonitorStatus::Down);
    assert_eq!(tr1, Transition::None);

    let (s2, tr2) = apply(&s1, Outcome::Degraded, &t);
    assert_eq!(s2.status, MonitorStatus::Up);
    assert_eq!(s2.consecutive_degraded, 1);
    assert_eq!(s2.consecutive_successes, 2);
    assert_eq!(tr2, Transition::Recovered);

    let (s3, tr3) = apply(&s2, Outcome::Degraded, &t);
    assert_eq!(s3.status, MonitorStatus::Degraded);
    assert_eq!(s3.consecutive_degraded, 2);
    assert_eq!(tr3, Transition::BecameDegraded);
}

#[test]
fn pending_first_up_becomes_up() {
    let t = default_thresholds();
    let s0 = state(MonitorStatus::Pending);

    let (s1, tr1) = apply(&s0, Outcome::Up, &t);
    assert_eq!(s1.status, MonitorStatus::Up);
    assert_eq!(s1.consecutive_successes, 1);
    assert_eq!(tr1, Transition::None);
}

#[test]
fn pending_two_fails_opens_down() {
    let t = default_thresholds();
    let s0 = state(MonitorStatus::Pending);

    let (s1, tr1) = apply(&s0, Outcome::Fail, &t);
    assert_eq!(s1.status, MonitorStatus::Pending);
    assert_eq!(s1.consecutive_failures, 1);
    assert_eq!(tr1, Transition::None);

    let (s2, tr2) = apply(&s1, Outcome::Fail, &t);
    assert_eq!(s2.status, MonitorStatus::Down);
    assert_eq!(s2.consecutive_failures, 2);
    assert_eq!(tr2, Transition::OpenedDown);
}

#[test]
fn blocked_ssrf_changes_nothing() {
    let t = default_thresholds();
    for status in [
        MonitorStatus::Pending,
        MonitorStatus::Up,
        MonitorStatus::Degraded,
        MonitorStatus::Down,
        MonitorStatus::Paused,
    ] {
        let s0 = MonitorState {
            status,
            consecutive_failures: 1,
            consecutive_successes: 1,
            consecutive_degraded: 1,
        };
        let (s1, tr) = apply(&s0, Outcome::BlockedSsrf, &t);
        assert_eq!(s1, s0);
        assert_eq!(tr, Transition::None);
    }
}

#[test]
fn paused_ignores_everything() {
    let t = default_thresholds();
    let s0 = MonitorState {
        status: MonitorStatus::Paused,
        consecutive_failures: 3,
        consecutive_successes: 2,
        consecutive_degraded: 1,
    };

    for outcome in [
        Outcome::Up,
        Outcome::Degraded,
        Outcome::Fail,
        Outcome::BlockedSsrf,
    ] {
        let (s1, tr) = apply(&s0, outcome, &t);
        assert_eq!(s1, s0);
        assert_eq!(tr, Transition::None);
    }
}

#[test]
fn resume_resets_counters_to_pending() {
    let s0 = MonitorState {
        status: MonitorStatus::Paused,
        consecutive_failures: 5,
        consecutive_successes: 3,
        consecutive_degraded: 2,
    };
    let s1 = resume(&s0);
    assert_eq!(
        s1,
        MonitorState {
            status: MonitorStatus::Pending,
            consecutive_failures: 0,
            consecutive_successes: 0,
            consecutive_degraded: 0,
        }
    );
}

#[test]
fn no_transition_without_status_change() {
    let outcomes = [
        Outcome::Up,
        Outcome::Degraded,
        Outcome::Fail,
        Outcome::BlockedSsrf,
    ];
    let statuses = [
        MonitorStatus::Pending,
        MonitorStatus::Up,
        MonitorStatus::Degraded,
        MonitorStatus::Down,
        MonitorStatus::Paused,
    ];

    for status in statuses {
        assert_eq!(MonitorStatus::from_str(status.as_str()).unwrap(), status);
        assert_eq!(status.to_string(), status.as_str());
    }
    for outcome in outcomes {
        assert_eq!(Outcome::from_str(outcome.as_str()).unwrap(), outcome);
        assert_eq!(outcome.to_string(), outcome.as_str());
    }

    let threshold_sets = [
        Thresholds {
            failure: 1,
            recovery: 1,
            degraded: 1,
        },
        default_thresholds(),
        Thresholds {
            failure: 3,
            recovery: 3,
            degraded: 3,
        },
    ];

    fn check_sequences(
        s: MonitorState,
        depth: usize,
        outcomes: &[Outcome; 4],
        t: &Thresholds,
    ) {
        if depth == 0 {
            return;
        }
        for &outcome in outcomes {
            let (next, tr) = apply(&s, outcome, t);
            match tr {
                Transition::None => {
                    let allowed_pending_init = s.status == MonitorStatus::Pending
                        && (next.status == MonitorStatus::Up
                            || next.status == MonitorStatus::Degraded);
                    assert!(
                        next.status == s.status || allowed_pending_init,
                        "Transition::None with unexpected status change: {:?} -> {:?} on {:?}",
                        s.status,
                        next.status,
                        outcome
                    );
                }
                Transition::OpenedDown => {
                    assert_ne!(s.status, MonitorStatus::Down);
                    assert_ne!(s.status, MonitorStatus::Paused);
                    assert_eq!(next.status, MonitorStatus::Down);
                }
                Transition::Recovered => {
                    assert_eq!(s.status, MonitorStatus::Down);
                    assert_eq!(next.status, MonitorStatus::Up);
                }
                Transition::BecameDegraded => {
                    assert_eq!(s.status, MonitorStatus::Up);
                    assert_eq!(next.status, MonitorStatus::Degraded);
                }
                Transition::RecoveredFromDegraded => {
                    assert_eq!(s.status, MonitorStatus::Degraded);
                    assert_eq!(next.status, MonitorStatus::Up);
                }
            }
            check_sequences(next, depth - 1, outcomes, t);
        }
    }

    for &t in &threshold_sets {
        for &start in &statuses {
            check_sequences(state(start), 5, &outcomes, &t);
        }
    }
}
