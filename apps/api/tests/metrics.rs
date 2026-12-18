mod common;

use axum::http::{Method, StatusCode};
use common::*;
use sqlx::PgPool;
use uuid::Uuid;

async fn seed_monitor(pool: &PgPool, org_id: Uuid) -> Uuid {
    sqlx::query_scalar(
        "INSERT INTO monitors (organization_id, environment, name, url, interval_sec, status, next_check_at) \
         VALUES ($1, 'production', $2, 'https://example.com/health', 60, 'up', now()) \
         RETURNING id",
    )
    .bind(org_id)
    .bind(format!("mon-{}", Uuid::new_v4()))
    .fetch_one(pool)
    .await
    .unwrap()
}

async fn seed_check(
    pool: &PgPool,
    org_id: Uuid,
    monitor_id: Uuid,
    status: &str,
    latency_ms: Option<i32>,
    hours_ago: f64,
) {
    sqlx::query(
        "INSERT INTO check_results (monitor_id, organization_id, checked_at, status, latency_ms) \
         VALUES ($1, $2, now() - ($3::float8 * interval '1 hour'), $4, $5)",
    )
    .bind(monitor_id)
    .bind(org_id)
    .bind(hours_ago)
    .bind(status)
    .bind(latency_ms)
    .execute(pool)
    .await
    .unwrap();
}

#[sqlx::test(migrations = "../../migrations")]
async fn metrics_24h_computes_uptime_and_percentiles(pool: PgPool) {
    let org = new_org(&pool).await;
    let viewer = Uuid::new_v4();
    add_member(&pool, org, viewer, "viewer").await;
    let mon = seed_monitor(&pool, org).await;

    // 10 checks within 24h: 8 up, 1 degraded, 1 fail -> 9/10 successful = 90.0% uptime.
    // Latencies (all 10 non-null): 10, 20, 30, 40, 50, 60, 70, 80, 90, 100 -> avg = 55.0
    for (i, lat) in [10, 20, 30, 40, 50, 60, 70, 80, 90, 100].into_iter().enumerate() {
        let status = match i {
            8 => "degraded",
            9 => "fail",
            _ => "up",
        };
        seed_check(&pool, org, mon, status, Some(lat), 1.0 + (i as f64) * 0.1).await;
    }
    // Check older than 24h should be excluded from 24h window.
    seed_check(&pool, org, mon, "fail", Some(9999), 30.0).await;

    let res = send(
        test_app(pool.clone()),
        Method::GET,
        &format!("/api/v1/orgs/{org}/monitors/{mon}/metrics?window=24h"),
        Some(viewer),
        None,
    )
    .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.body);
    assert_eq!(res.body["monitor_id"], mon.to_string());
    assert_eq!(res.body["window"], "24h");
    assert_eq!(res.body["total_checks"], 10);
    assert_eq!(res.body["successful_checks"], 9);

    let uptime = res.body["uptime_pct"].as_f64().unwrap();
    assert!((uptime - 90.0).abs() < 1e-6, "uptime={uptime}");

    let avg = res.body["avg_latency_ms"].as_f64().unwrap();
    assert!((avg - 55.0).abs() < 1e-6, "avg={avg}");

    let p50 = res.body["p50_latency_ms"].as_f64().unwrap();
    assert!((p50 - 55.0).abs() < 1e-6, "p50={p50}");

    let p95 = res.body["p95_latency_ms"].as_f64().unwrap();
    assert!((p95 - 95.5).abs() < 1e-6, "p95={p95}");

    let p99 = res.body["p99_latency_ms"].as_f64().unwrap();
    assert!((p99 - 99.1).abs() < 1e-6, "p99={p99}");

    let series = res.body["series"].as_array().unwrap();
    assert!(!series.is_empty(), "series should not be empty");
    let series_total: i64 = series.iter().map(|b| b["total_checks"].as_i64().unwrap()).sum();
    assert_eq!(series_total, 10);
}

#[sqlx::test(migrations = "../../migrations")]
async fn metrics_excludes_blocked_ssrf_from_uptime(pool: PgPool) {
    let org = new_org(&pool).await;
    let viewer = Uuid::new_v4();
    add_member(&pool, org, viewer, "viewer").await;
    let mon = seed_monitor(&pool, org).await;

    seed_check(&pool, org, mon, "up", Some(100), 1.0).await;
    seed_check(&pool, org, mon, "up", Some(200), 1.1).await;
    seed_check(&pool, org, mon, "fail", Some(300), 1.2).await;
    // blocked_ssrf checks must not count toward total_checks, uptime, or latency percentiles.
    for _ in 0..5 {
        seed_check(&pool, org, mon, "blocked_ssrf", Some(5000), 1.3).await;
    }

    let res = send(
        test_app(pool.clone()),
        Method::GET,
        &format!("/api/v1/orgs/{org}/monitors/{mon}/metrics"),
        Some(viewer),
        None,
    )
    .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.body);
    assert_eq!(res.body["window"], "24h");
    assert_eq!(res.body["total_checks"], 3);
    assert_eq!(res.body["successful_checks"], 2);

    let uptime = res.body["uptime_pct"].as_f64().unwrap();
    assert!((uptime - (200.0 / 3.0)).abs() < 1e-6, "uptime={uptime}");

    let avg = res.body["avg_latency_ms"].as_f64().unwrap();
    assert!((avg - 200.0).abs() < 1e-6, "avg={avg}");
}

#[sqlx::test(migrations = "../../migrations")]
async fn metrics_empty_monitor_returns_zero_counts_null_uptime(pool: PgPool) {
    let org = new_org(&pool).await;
    let viewer = Uuid::new_v4();
    add_member(&pool, org, viewer, "viewer").await;
    let mon = seed_monitor(&pool, org).await;

    let res = send(
        test_app(pool.clone()),
        Method::GET,
        &format!("/api/v1/orgs/{org}/monitors/{mon}/metrics?window=7d"),
        Some(viewer),
        None,
    )
    .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.body);
    assert_eq!(res.body["window"], "7d");
    assert_eq!(res.body["total_checks"], 0);
    assert_eq!(res.body["successful_checks"], 0);
    assert!(res.body["uptime_pct"].is_null());
    assert!(res.body["avg_latency_ms"].is_null());
    assert!(res.body["p50_latency_ms"].is_null());
    assert!(res.body["p95_latency_ms"].is_null());
    assert!(res.body["p99_latency_ms"].is_null());
    assert_eq!(res.body["series"].as_array().unwrap().len(), 0);
}

#[sqlx::test(migrations = "../../migrations")]
async fn metrics_90d_uses_daily_rollups(pool: PgPool) {
    let org = new_org(&pool).await;
    let viewer = Uuid::new_v4();
    add_member(&pool, org, viewer, "viewer").await;
    let mon = seed_monitor(&pool, org).await;

    // Seed two past days in monitor_daily_rollups (no raw check_results for those days).
    sqlx::query(
        "INSERT INTO monitor_daily_rollups \
         (monitor_id, organization_id, day, total_checks, successful_checks, avg_latency_ms, p95_latency_ms, downtime_seconds) \
         VALUES \
         ($1, $2, (now() AT TIME ZONE 'UTC')::date - 2, 100, 95, 120, 250, 300), \
         ($1, $2, (now() AT TIME ZONE 'UTC')::date - 1, 100, 100, 80, 150, 0), \
         ($1, $2, (now() AT TIME ZONE 'UTC')::date - 95, 500, 0, 999, 999, 9999)",
    )
    .bind(mon)
    .bind(org)
    .execute(&pool)
    .await
    .unwrap();

    let res = send(
        test_app(pool.clone()),
        Method::GET,
        &format!("/api/v1/orgs/{org}/monitors/{mon}/metrics?window=90d"),
        Some(viewer),
        None,
    )
    .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.body);
    assert_eq!(res.body["window"], "90d");
    assert_eq!(res.body["total_checks"], 200);
    assert_eq!(res.body["successful_checks"], 195);

    let uptime = res.body["uptime_pct"].as_f64().unwrap();
    assert!((uptime - 97.5).abs() < 1e-6, "uptime={uptime}");

    let avg = res.body["avg_latency_ms"].as_f64().unwrap();
    assert!((avg - 100.0).abs() < 1e-6, "avg={avg}");

    let p95 = res.body["p95_latency_ms"].as_f64().unwrap();
    assert!((p95 - 200.0).abs() < 1e-6, "p95={p95}");

    let series = res.body["series"].as_array().unwrap();
    assert_eq!(series.len(), 2);
    assert_eq!(series[0]["total_checks"], 100);
    assert_eq!(series[0]["successful_checks"], 95);
    assert_eq!(series[1]["total_checks"], 100);
    assert_eq!(series[1]["successful_checks"], 100);
}

#[sqlx::test(migrations = "../../migrations")]
async fn metrics_invalid_window_400(pool: PgPool) {
    let org = new_org(&pool).await;
    let viewer = Uuid::new_v4();
    add_member(&pool, org, viewer, "viewer").await;
    let mon = seed_monitor(&pool, org).await;

    let res = send(
        test_app(pool.clone()),
        Method::GET,
        &format!("/api/v1/orgs/{org}/monitors/{mon}/metrics?window=1y"),
        Some(viewer),
        None,
    )
    .await;
    res.assert_problem(400);
}

#[sqlx::test(migrations = "../../migrations")]
async fn metrics_cross_org_404(pool: PgPool) {
    let org_a = new_org(&pool).await;
    let org_b = new_org(&pool).await;
    let user_a = Uuid::new_v4();
    add_member(&pool, org_a, user_a, "viewer").await;
    let mon_b = seed_monitor(&pool, org_b).await;

    let res = send(
        test_app(pool.clone()),
        Method::GET,
        &format!("/api/v1/orgs/{org_a}/monitors/{mon_b}/metrics"),
        Some(user_a),
        None,
    )
    .await;
    res.assert_problem(404);
}
