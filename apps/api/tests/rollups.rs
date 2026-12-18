mod common;

use common::new_org;
use relaypulse_api::rollups::{aggregate_day, purge_expired_checks};
use sqlx::{types::chrono::NaiveDate, PgPool};
use uuid::Uuid;

async fn seed_monitor(pool: &PgPool, org_id: Uuid, interval_sec: i32) -> Uuid {
    sqlx::query_scalar(
        "INSERT INTO monitors (organization_id, environment, name, url, interval_sec, status, next_check_at) \
         VALUES ($1, 'production', $2, 'https://example.com/health', $3, 'up', now()) \
         RETURNING id",
    )
    .bind(org_id)
    .bind(format!("mon-{}", Uuid::new_v4()))
    .bind(interval_sec)
    .fetch_one(pool)
    .await
    .unwrap()
}

async fn seed_check_at(
    pool: &PgPool,
    org_id: Uuid,
    monitor_id: Uuid,
    status: &str,
    latency_ms: Option<i32>,
    checked_at_iso: &str,
) {
    sqlx::query(
        "INSERT INTO check_results (monitor_id, organization_id, checked_at, status, latency_ms) \
         VALUES ($1, $2, $3::timestamptz, $4, $5)",
    )
    .bind(monitor_id)
    .bind(org_id)
    .bind(checked_at_iso)
    .bind(status)
    .bind(latency_ms)
    .execute(pool)
    .await
    .unwrap();
}

#[derive(sqlx::FromRow)]
struct RollupRow {
    organization_id: Uuid,
    total_checks: i32,
    successful_checks: i32,
    avg_latency_ms: Option<i32>,
    p95_latency_ms: Option<i32>,
    downtime_seconds: i32,
}

#[sqlx::test(migrations = "../../migrations")]
async fn aggregate_day_computes_counts_avg_p95_and_downtime(pool: PgPool) {
    let org = new_org(&pool).await;
    let mon = seed_monitor(&pool, org, 60).await;
    let day = NaiveDate::from_ymd_opt(2026, 12, 17).unwrap();

    // 7 up (10..=70), 1 degraded (80), 2 fail with latency (90, 100), 1 fail with NULL latency.
    // Total non-blocked = 11, successful = 8, fails = 3 -> downtime = 3 * 60 = 180s.
    // Non-null latencies = 10, 20, ..., 100 -> avg = 55.0 -> 55, p95 = 95.5 -> 96.
    for (i, lat) in [10, 20, 30, 40, 50, 60, 70, 80, 90, 100].into_iter().enumerate() {
        let status = match i {
            7 => "degraded",
            8 | 9 => "fail",
            _ => "up",
        };
        let ts = format!("2026-12-17T{:02}:00:00Z", i + 1);
        seed_check_at(&pool, org, mon, status, Some(lat), &ts).await;
    }
    seed_check_at(&pool, org, mon, "fail", None, "2026-12-17T23:59:59Z").await;

    // blocked_ssrf on the same day must be excluded.
    seed_check_at(&pool, org, mon, "blocked_ssrf", Some(5000), "2026-12-17T12:00:00Z").await;

    // Adjacent UTC day boundaries must be excluded.
    seed_check_at(&pool, org, mon, "up", Some(999), "2026-12-16T23:59:59Z").await;
    seed_check_at(&pool, org, mon, "fail", Some(999), "2026-12-18T00:00:00Z").await;

    let affected = aggregate_day(&pool, day).await.unwrap();
    assert_eq!(affected, 1);

    let row: RollupRow = sqlx::query_as(
        "SELECT organization_id, total_checks, successful_checks, avg_latency_ms, p95_latency_ms, downtime_seconds \
         FROM monitor_daily_rollups WHERE monitor_id = $1 AND day = $2",
    )
    .bind(mon)
    .bind(day)
    .fetch_one(&pool)
    .await
    .unwrap();

    assert_eq!(row.organization_id, org);
    assert_eq!(row.total_checks, 11);
    assert_eq!(row.successful_checks, 8);
    assert_eq!(row.avg_latency_ms, Some(55));
    assert_eq!(row.p95_latency_ms, Some(96));
    assert_eq!(row.downtime_seconds, 180);

    // Day with no checks returns 0 affected rows.
    let empty_day = NaiveDate::from_ymd_opt(2026, 12, 10).unwrap();
    assert_eq!(aggregate_day(&pool, empty_day).await.unwrap(), 0);
}

#[sqlx::test(migrations = "../../migrations")]
async fn aggregate_day_is_idempotent(pool: PgPool) {
    let org = new_org(&pool).await;
    let mon = seed_monitor(&pool, org, 30).await;
    let day = NaiveDate::from_ymd_opt(2026, 12, 17).unwrap();

    seed_check_at(&pool, org, mon, "up", Some(100), "2026-12-17T01:00:00Z").await;
    seed_check_at(&pool, org, mon, "up", Some(200), "2026-12-17T02:00:00Z").await;

    assert_eq!(aggregate_day(&pool, day).await.unwrap(), 1);
    assert_eq!(aggregate_day(&pool, day).await.unwrap(), 1);

    let count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM monitor_daily_rollups WHERE monitor_id = $1 AND day = $2",
    )
    .bind(mon)
    .bind(day)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(count, 1);

    // Add a fail check and re-aggregate; row is updated in place.
    seed_check_at(&pool, org, mon, "fail", Some(300), "2026-12-17T03:00:00Z").await;
    assert_eq!(aggregate_day(&pool, day).await.unwrap(), 1);

    let row: RollupRow = sqlx::query_as(
        "SELECT organization_id, total_checks, successful_checks, avg_latency_ms, p95_latency_ms, downtime_seconds \
         FROM monitor_daily_rollups WHERE monitor_id = $1 AND day = $2",
    )
    .bind(mon)
    .bind(day)
    .fetch_one(&pool)
    .await
    .unwrap();

    assert_eq!(row.total_checks, 3);
    assert_eq!(row.successful_checks, 2);
    assert_eq!(row.avg_latency_ms, Some(200));
    assert_eq!(row.downtime_seconds, 30);
}

#[sqlx::test(migrations = "../../migrations")]
async fn purge_expired_checks_deletes_only_older_than_retention(pool: PgPool) {
    let org = new_org(&pool).await;
    let mon = seed_monitor(&pool, org, 60).await;

    // 2 expired checks (> 30 days old)
    sqlx::query(
        "INSERT INTO check_results (monitor_id, organization_id, checked_at, status, latency_ms) \
         VALUES ($1, $2, now() - interval '31 days', 'up', 50), \
                ($1, $2, now() - interval '45 days', 'fail', 100)",
    )
    .bind(mon)
    .bind(org)
    .execute(&pool)
    .await
    .unwrap();

    // 2 recent checks (< 30 days old)
    sqlx::query(
        "INSERT INTO check_results (monitor_id, organization_id, checked_at, status, latency_ms) \
         VALUES ($1, $2, now() - interval '29 days', 'up', 40), \
                ($1, $2, now() - interval '1 hour', 'up', 30)",
    )
    .bind(mon)
    .bind(org)
    .execute(&pool)
    .await
    .unwrap();

    let deleted = purge_expired_checks(&pool, 30).await.unwrap();
    assert_eq!(deleted, 2);

    let remaining: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM check_results WHERE monitor_id = $1",
    )
    .bind(mon)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(remaining, 2);

    let old_remaining: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM check_results WHERE monitor_id = $1 AND checked_at < now() - interval '30 days'",
    )
    .bind(mon)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(old_remaining, 0);
}
