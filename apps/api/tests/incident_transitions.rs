mod common;

use relaypulse_api::checker::CheckResult;
use relaypulse_api::monitor_state::{Outcome, Transition};
use relaypulse_api::scheduler::persist_result;
use sqlx::PgPool;
use uuid::Uuid;

async fn seed_monitor(
    pool: &PgPool,
    org_id: Uuid,
    failure_threshold: i32,
    recovery_threshold: i32,
) -> Uuid {
    sqlx::query_scalar(
        "INSERT INTO monitors (
            organization_id, environment, name, url, interval_sec,
            status, next_check_at, failure_threshold, recovery_threshold
         )
         VALUES ($1, 'production', $2, 'https://example.com/health', 60, 'up', now(), $3, $4)
         RETURNING id",
    )
    .bind(org_id)
    .bind(format!("mon-{}", Uuid::new_v4()))
    .bind(failure_threshold)
    .bind(recovery_threshold)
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

fn http_fail_result(code: u16) -> CheckResult {
    CheckResult {
        outcome: Outcome::Fail,
        http_status: Some(code),
        latency_ms: Some(120),
        dns_ms: Some(5),
        tls_ms: None,
        ttfb_ms: Some(110),
        cert_days_remaining: None,
        error_code: Some("http_status"),
        error_message: Some(format!("unexpected status {code}")),
    }
}

fn timeout_fail_result() -> CheckResult {
    CheckResult {
        outcome: Outcome::Fail,
        http_status: None,
        latency_ms: Some(10_000),
        dns_ms: Some(5),
        tls_ms: None,
        ttfb_ms: None,
        cert_days_remaining: None,
        error_code: Some("timeout"),
        error_message: Some("request timed out".to_string()),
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

#[derive(sqlx::FromRow)]
struct IncidentRow {
    status: String,
    severity: String,
    root_cause: Option<String>,
    has_resolved_at: bool,
    mttr_seconds: Option<i32>,
}

#[sqlx::test(migrations = "../../migrations")]
async fn two_fails_open_incident_with_root_cause(pool: PgPool) {
    let org = common::new_org(&pool).await;
    let monitor_id = seed_monitor(&pool, org, 2, 2).await;

    let t1 = persist_result(&pool, monitor_id, &http_fail_result(503))
        .await
        .unwrap();
    assert_eq!(t1, Some(Transition::None));

    let count_after_one: i64 =
        sqlx::query_scalar("SELECT count(*) FROM incidents WHERE monitor_id = $1")
            .bind(monitor_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(count_after_one, 0);

    let t2 = persist_result(&pool, monitor_id, &http_fail_result(503))
        .await
        .unwrap();
    assert_eq!(t2, Some(Transition::OpenedDown));

    let row: IncidentRow = sqlx::query_as(
        "SELECT status, severity, root_cause, resolved_at IS NOT NULL AS has_resolved_at, mttr_seconds
         FROM incidents WHERE monitor_id = $1",
    )
    .bind(monitor_id)
    .fetch_one(&pool)
    .await
    .unwrap();

    assert_eq!(row.status, "open");
    assert_eq!(row.severity, "major");
    assert_eq!(row.root_cause.as_deref(), Some("HTTP 503"));
    assert!(!row.has_resolved_at);
    assert!(row.mttr_seconds.is_none());
}

#[sqlx::test(migrations = "../../migrations")]
async fn recovery_resolves_open_incident_and_sets_mttr(pool: PgPool) {
    let org = common::new_org(&pool).await;
    let monitor_id = seed_monitor(&pool, org, 2, 2).await;

    persist_result(&pool, monitor_id, &http_fail_result(502))
        .await
        .unwrap();
    let t = persist_result(&pool, monitor_id, &http_fail_result(502))
        .await
        .unwrap();
    assert_eq!(t, Some(Transition::OpenedDown));

    sqlx::query(
        "UPDATE incidents SET opened_at = now() - interval '120 seconds' WHERE monitor_id = $1",
    )
    .bind(monitor_id)
    .execute(&pool)
    .await
    .unwrap();

    let t_up1 = persist_result(&pool, monitor_id, &up_result()).await.unwrap();
    assert_eq!(t_up1, Some(Transition::None));

    let status_mid: String =
        sqlx::query_scalar("SELECT status FROM incidents WHERE monitor_id = $1")
            .bind(monitor_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(status_mid, "open");

    let t_up2 = persist_result(&pool, monitor_id, &up_result()).await.unwrap();
    assert_eq!(t_up2, Some(Transition::Recovered));

    let row: IncidentRow = sqlx::query_as(
        "SELECT status, severity, root_cause, resolved_at IS NOT NULL AS has_resolved_at, mttr_seconds
         FROM incidents WHERE monitor_id = $1",
    )
    .bind(monitor_id)
    .fetch_one(&pool)
    .await
    .unwrap();

    assert_eq!(row.status, "resolved");
    assert!(row.has_resolved_at);
    let mttr = row.mttr_seconds.expect("mttr_seconds should be set");
    assert!(mttr >= 120, "expected mttr >= 120, got {mttr}");
}

#[sqlx::test(migrations = "../../migrations")]
async fn recovery_resolves_acknowledged_incident(pool: PgPool) {
    let org = common::new_org(&pool).await;
    let monitor_id = seed_monitor(&pool, org, 2, 1).await;

    persist_result(&pool, monitor_id, &http_fail_result(500))
        .await
        .unwrap();
    let t = persist_result(&pool, monitor_id, &http_fail_result(500))
        .await
        .unwrap();
    assert_eq!(t, Some(Transition::OpenedDown));

    sqlx::query(
        "UPDATE incidents
         SET status = 'acknowledged', acknowledged_at = now()
         WHERE monitor_id = $1",
    )
    .bind(monitor_id)
    .execute(&pool)
    .await
    .unwrap();

    let t_rec = persist_result(&pool, monitor_id, &up_result()).await.unwrap();
    assert_eq!(t_rec, Some(Transition::Recovered));

    let row: IncidentRow = sqlx::query_as(
        "SELECT status, severity, root_cause, resolved_at IS NOT NULL AS has_resolved_at, mttr_seconds
         FROM incidents WHERE monitor_id = $1",
    )
    .bind(monitor_id)
    .fetch_one(&pool)
    .await
    .unwrap();

    assert_eq!(row.status, "resolved");
    assert!(row.has_resolved_at);
    assert!(row.mttr_seconds.is_some());
}

#[sqlx::test(migrations = "../../migrations")]
async fn repeated_fails_do_not_duplicate_open_incident(pool: PgPool) {
    let org = common::new_org(&pool).await;
    let monitor_id = seed_monitor(&pool, org, 2, 2).await;

    persist_result(&pool, monitor_id, &http_fail_result(503))
        .await
        .unwrap();
    let t2 = persist_result(&pool, monitor_id, &http_fail_result(503))
        .await
        .unwrap();
    assert_eq!(t2, Some(Transition::OpenedDown));

    let t3 = persist_result(&pool, monitor_id, &http_fail_result(503))
        .await
        .unwrap();
    assert_eq!(t3, Some(Transition::None));

    let t4 = persist_result(&pool, monitor_id, &timeout_fail_result())
        .await
        .unwrap();
    assert_eq!(t4, Some(Transition::None));

    let count: i64 =
        sqlx::query_scalar("SELECT count(*) FROM incidents WHERE monitor_id = $1")
            .bind(monitor_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(count, 1);
}

#[sqlx::test(migrations = "../../migrations")]
async fn new_outage_after_recovery_opens_second_incident(pool: PgPool) {
    let org = common::new_org(&pool).await;
    let monitor_id = seed_monitor(&pool, org, 2, 2).await;

    // First outage
    persist_result(&pool, monitor_id, &http_fail_result(503))
        .await
        .unwrap();
    assert_eq!(
        persist_result(&pool, monitor_id, &http_fail_result(503))
            .await
            .unwrap(),
        Some(Transition::OpenedDown)
    );

    // Recovery
    persist_result(&pool, monitor_id, &up_result()).await.unwrap();
    assert_eq!(
        persist_result(&pool, monitor_id, &up_result()).await.unwrap(),
        Some(Transition::Recovered)
    );

    // Second outage
    persist_result(&pool, monitor_id, &timeout_fail_result())
        .await
        .unwrap();
    assert_eq!(
        persist_result(&pool, monitor_id, &timeout_fail_result())
            .await
            .unwrap(),
        Some(Transition::OpenedDown)
    );

    let rows: Vec<IncidentRow> = sqlx::query_as(
        "SELECT status, severity, root_cause, resolved_at IS NOT NULL AS has_resolved_at, mttr_seconds
         FROM incidents
         WHERE monitor_id = $1
         ORDER BY opened_at ASC",
    )
    .bind(monitor_id)
    .fetch_all(&pool)
    .await
    .unwrap();

    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].status, "resolved");
    assert_eq!(rows[0].root_cause.as_deref(), Some("HTTP 503"));
    assert_eq!(rows[1].status, "open");
    assert_eq!(rows[1].root_cause.as_deref(), Some("request timed out"));
}

#[sqlx::test(migrations = "../../migrations")]
async fn blocked_ssrf_does_not_open_incident(pool: PgPool) {
    let org = common::new_org(&pool).await;
    let monitor_id = seed_monitor(&pool, org, 1, 1).await;

    let t1 = persist_result(&pool, monitor_id, &blocked_ssrf_result())
        .await
        .unwrap();
    assert_eq!(t1, Some(Transition::None));

    let t2 = persist_result(&pool, monitor_id, &blocked_ssrf_result())
        .await
        .unwrap();
    assert_eq!(t2, Some(Transition::None));

    let count: i64 =
        sqlx::query_scalar("SELECT count(*) FROM incidents WHERE monitor_id = $1")
            .bind(monitor_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(count, 0);
}
