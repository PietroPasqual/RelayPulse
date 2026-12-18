mod common;

use std::collections::HashSet;

use relaypulse_api::checker::CheckResult;
use relaypulse_api::monitor_state::{Outcome, Transition};
use relaypulse_api::scheduler::{claim_due, persist_result};
use sqlx::PgPool;
use uuid::Uuid;

async fn seed_monitor(
    pool: &PgPool,
    org_id: Uuid,
    status: &str,
    interval_sec: i32,
    next_check_offset_secs: i64,
    failure_threshold: i32,
) -> Uuid {
    sqlx::query_scalar(
        "INSERT INTO monitors (
            organization_id, environment, name, url, interval_sec,
            status, next_check_at, failure_threshold
         )
         VALUES ($1, 'production', $2, 'https://example.com/health', $3, $4, now() + make_interval(secs => $5::double precision), $6)
         RETURNING id",
    )
    .bind(org_id)
    .bind(format!("mon-{}", Uuid::new_v4()))
    .bind(interval_sec)
    .bind(status)
    .bind(next_check_offset_secs as f64)
    .bind(failure_threshold)
    .fetch_one(pool)
    .await
    .unwrap()
}

fn up_result() -> CheckResult {
    CheckResult {
        outcome: Outcome::Up,
        http_status: Some(200),
        latency_ms: Some(42),
        dns_ms: Some(5),
        tls_ms: None,
        ttfb_ms: Some(30),
        cert_days_remaining: None,
        error_code: None,
        error_message: None,
    }
}

fn fail_result() -> CheckResult {
    CheckResult {
        outcome: Outcome::Fail,
        http_status: Some(503),
        latency_ms: Some(120),
        dns_ms: Some(5),
        tls_ms: None,
        ttfb_ms: Some(110),
        cert_days_remaining: None,
        error_code: Some("http_status"),
        error_message: Some("unexpected status 503".to_string()),
    }
}

fn blocked_ssrf_result() -> CheckResult {
    CheckResult {
        outcome: Outcome::BlockedSsrf,
        http_status: None,
        latency_ms: None,
        dns_ms: Some(3),
        tls_ms: None,
        ttfb_ms: None,
        cert_days_remaining: None,
        error_code: Some("ssrf_blocked"),
        error_message: Some("target address is blocked by SSRF policy".to_string()),
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn claim_returns_only_due_unpaused_monitors(pool: PgPool) {
    let org = common::new_org(&pool).await;
    let due_id = seed_monitor(&pool, org, "up", 60, -10, 2).await;
    let _paused_id = seed_monitor(&pool, org, "paused", 60, -10, 2).await;
    let _future_id = seed_monitor(&pool, org, "up", 60, 60, 2).await;

    let claimed = claim_due(&pool, 10).await.unwrap();
    assert_eq!(claimed.len(), 1);
    assert_eq!(claimed[0].id, due_id);
    assert_eq!(claimed[0].organization_id, org);
}

#[sqlx::test(migrations = "../../migrations")]
async fn claim_bumps_next_check_at_by_interval(pool: PgPool) {
    let org = common::new_org(&pool).await;
    let id = seed_monitor(&pool, org, "pending", 60, -5, 2).await;

    let first = claim_due(&pool, 10).await.unwrap();
    assert_eq!(first.len(), 1);
    assert_eq!(first[0].id, id);

    let second = claim_due(&pool, 10).await.unwrap();
    assert!(second.is_empty());

    let bumped: bool = sqlx::query_scalar(
        "SELECT next_check_at > now() + interval '50 seconds' FROM monitors WHERE id = $1",
    )
    .bind(id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(bumped);
}

#[sqlx::test(migrations = "../../migrations")]
async fn claim_respects_limit_and_order(pool: PgPool) {
    let org = common::new_org(&pool).await;
    let m1 = seed_monitor(&pool, org, "up", 60, -30, 2).await;
    let m2 = seed_monitor(&pool, org, "up", 60, -20, 2).await;
    let m3 = seed_monitor(&pool, org, "up", 60, -10, 2).await;

    let first = claim_due(&pool, 2).await.unwrap();
    assert_eq!(first.len(), 2);
    assert_eq!(first[0].id, m1);
    assert_eq!(first[1].id, m2);

    let second = claim_due(&pool, 2).await.unwrap();
    assert_eq!(second.len(), 1);
    assert_eq!(second[0].id, m3);
}

#[sqlx::test(migrations = "../../migrations")]
async fn concurrent_claims_never_return_the_same_monitor(pool: PgPool) {
    let org = common::new_org(&pool).await;
    let mut expected = HashSet::new();
    for i in 0..20 {
        let id = seed_monitor(&pool, org, "up", 60, -30 - i, 2).await;
        expected.insert(id);
    }

    let mut handles = Vec::new();
    for _ in 0..8 {
        let p = pool.clone();
        handles.push(tokio::spawn(async move { claim_due(&p, 5).await.unwrap() }));
    }

    let mut seen = Vec::new();
    for h in handles {
        let batch = h.await.unwrap();
        for m in batch {
            seen.push(m.id);
        }
    }

    assert_eq!(seen.len(), 20);
    let unique: HashSet<Uuid> = seen.into_iter().collect();
    assert_eq!(unique, expected);
}

#[sqlx::test(migrations = "../../migrations")]
async fn persist_two_fails_open_down_once(pool: PgPool) {
    let org = common::new_org(&pool).await;
    let id = seed_monitor(&pool, org, "up", 60, -5, 2).await;

    let t1 = persist_result(&pool, id, &fail_result()).await.unwrap();
    assert_eq!(t1, Some(Transition::None));

    let t2 = persist_result(&pool, id, &fail_result()).await.unwrap();
    assert_eq!(t2, Some(Transition::OpenedDown));

    let (status, failures): (String, i32) =
        sqlx::query_as("SELECT status, consecutive_failures FROM monitors WHERE id = $1")
            .bind(id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(status, "down");
    assert_eq!(failures, 2);

    let count: i64 =
        sqlx::query_scalar("SELECT count(*) FROM check_results WHERE monitor_id = $1")
            .bind(id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(count, 2);
}

#[sqlx::test(migrations = "../../migrations")]
async fn persist_fail_then_up_stays_up(pool: PgPool) {
    let org = common::new_org(&pool).await;
    let id = seed_monitor(&pool, org, "up", 60, -5, 2).await;

    let t1 = persist_result(&pool, id, &fail_result()).await.unwrap();
    assert_eq!(t1, Some(Transition::None));

    let t2 = persist_result(&pool, id, &up_result()).await.unwrap();
    assert_eq!(t2, Some(Transition::None));

    let (status, failures, successes): (String, i32, i32) = sqlx::query_as(
        "SELECT status, consecutive_failures, consecutive_successes FROM monitors WHERE id = $1",
    )
    .bind(id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(status, "up");
    assert_eq!(failures, 0);
    assert_eq!(successes, 1);
}

#[sqlx::test(migrations = "../../migrations")]
async fn persist_blocked_ssrf_records_row_without_counter_change(pool: PgPool) {
    let org = common::new_org(&pool).await;
    let id = seed_monitor(&pool, org, "up", 60, -5, 2).await;
    sqlx::query("UPDATE monitors SET consecutive_failures = 1 WHERE id = $1")
        .bind(id)
        .execute(&pool)
        .await
        .unwrap();

    let t = persist_result(&pool, id, &blocked_ssrf_result())
        .await
        .unwrap();
    assert_eq!(t, Some(Transition::None));

    let (status, failures, successes, degraded): (String, i32, i32, i32) = sqlx::query_as(
        "SELECT status, consecutive_failures, consecutive_successes, consecutive_degraded
         FROM monitors WHERE id = $1",
    )
    .bind(id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(status, "up");
    assert_eq!(failures, 1);
    assert_eq!(successes, 0);
    assert_eq!(degraded, 0);

    let row_status: String =
        sqlx::query_scalar("SELECT status FROM check_results WHERE monitor_id = $1")
            .bind(id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(row_status, "blocked_ssrf");
}

#[sqlx::test(migrations = "../../migrations")]
async fn persist_for_paused_monitor_writes_nothing(pool: PgPool) {
    let org = common::new_org(&pool).await;
    let id = seed_monitor(&pool, org, "paused", 60, -5, 2).await;

    let t = persist_result(&pool, id, &up_result()).await.unwrap();
    assert_eq!(t, None);

    let (status, has_checked): (String, bool) = sqlx::query_as(
        "SELECT status, last_checked_at IS NOT NULL FROM monitors WHERE id = $1",
    )
    .bind(id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(status, "paused");
    assert!(!has_checked);

    let count: i64 =
        sqlx::query_scalar("SELECT count(*) FROM check_results WHERE monitor_id = $1")
            .bind(id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(count, 0);
}

#[sqlx::test(migrations = "../../migrations")]
async fn persist_for_deleted_monitor_is_ok_none(pool: PgPool) {
    let missing_id = Uuid::new_v4();
    let t = persist_result(&pool, missing_id, &up_result()).await.unwrap();
    assert_eq!(t, None);
}

#[sqlx::test(migrations = "../../migrations")]
async fn concurrent_persist_serialises(pool: PgPool) {
    let org = common::new_org(&pool).await;
    let id = seed_monitor(&pool, org, "up", 60, -5, 2).await;

    let r1 = fail_result();
    let r2 = fail_result();
    let (res1, res2) = tokio::join!(
        persist_result(&pool, id, &r1),
        persist_result(&pool, id, &r2),
    );

    let t1 = res1.unwrap().unwrap();
    let t2 = res2.unwrap().unwrap();
    let mut transitions = vec![t1, t2];
    transitions.sort_by_key(|t| matches!(t, Transition::OpenedDown));
    assert_eq!(transitions, vec![Transition::None, Transition::OpenedDown]);

    let (status, failures): (String, i32) =
        sqlx::query_as("SELECT status, consecutive_failures FROM monitors WHERE id = $1")
            .bind(id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(status, "down");
    assert_eq!(failures, 2);

    let count: i64 =
        sqlx::query_scalar("SELECT count(*) FROM check_results WHERE monitor_id = $1")
            .bind(id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(count, 2);
}

#[sqlx::test(migrations = "../../migrations")]
async fn persist_stores_error_fields_and_latency(pool: PgPool) {
    let org = common::new_org(&pool).await;
    let id = seed_monitor(&pool, org, "up", 60, -5, 2).await;

    let result = CheckResult {
        outcome: Outcome::Fail,
        http_status: Some(503),
        latency_ms: Some(123),
        dns_ms: Some(12),
        tls_ms: None,
        ttfb_ms: Some(100),
        cert_days_remaining: None,
        error_code: Some("http_status"),
        error_message: Some("unexpected status 503".to_string()),
    };

    persist_result(&pool, id, &result).await.unwrap();

    #[derive(sqlx::FromRow)]
    struct CheckResultRow {
        status: String,
        http_status: Option<i32>,
        latency_ms: Option<i32>,
        dns_ms: Option<i32>,
        ttfb_ms: Option<i32>,
        error_code: Option<String>,
        error_message: Option<String>,
    }

    let row: CheckResultRow = sqlx::query_as(
        "SELECT status, http_status, latency_ms, dns_ms, ttfb_ms, error_code, error_message
         FROM check_results WHERE monitor_id = $1",
    )
    .bind(id)
    .fetch_one(&pool)
    .await
    .unwrap();

    assert_eq!(row.status, "fail");
    assert_eq!(row.http_status, Some(503));
    assert_eq!(row.latency_ms, Some(123));
    assert_eq!(row.dns_ms, Some(12));
    assert_eq!(row.ttfb_ms, Some(100));
    assert_eq!(row.error_code.as_deref(), Some("http_status"));
    assert_eq!(row.error_message.as_deref(), Some("unexpected status 503"));
}
