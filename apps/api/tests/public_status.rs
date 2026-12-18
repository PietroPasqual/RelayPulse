mod common;

use axum::{
    body::Body,
    http::{header, HeaderMap, Method, Request, StatusCode},
};
use common::*;
use http_body_util::BodyExt;
use serde_json::{json, Value};
use sqlx::PgPool;
use tower::ServiceExt;
use uuid::Uuid;

async fn get_public_status(pool: PgPool, slug: &str) -> (StatusCode, HeaderMap, Value) {
    let app = test_app(pool);
    let req = Request::builder()
        .method(Method::GET)
        .uri(format!("/api/v1/public/status/{slug}"))
        .body(Body::empty())
        .unwrap();
    let res = app.oneshot(req).await.unwrap();
    let status = res.status();
    let headers = res.headers().clone();
    let bytes = res.into_body().collect().await.unwrap().to_bytes();
    let body = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (status, headers, body)
}

async fn insert_org(pool: &PgPool, name: &str, slug: &str, status_page_enabled: bool) -> Uuid {
    sqlx::query_scalar(
        "INSERT INTO organizations (name, slug, status_page_enabled) VALUES ($1, $2, $3) RETURNING id",
    )
    .bind(name)
    .bind(slug)
    .bind(status_page_enabled)
    .fetch_one(pool)
    .await
    .unwrap()
}

async fn insert_monitor(
    pool: &PgPool,
    org_id: Uuid,
    name: &str,
    status: &str,
    is_public: bool,
) -> Uuid {
    sqlx::query_scalar(
        "INSERT INTO monitors (organization_id, environment, name, url, interval_sec, status, is_public) \
         VALUES ($1, 'production', $2, 'https://example.com/health', 60, $3, $4) \
         RETURNING id",
    )
    .bind(org_id)
    .bind(name)
    .bind(status)
    .bind(is_public)
    .fetch_one(pool)
    .await
    .unwrap()
}

#[sqlx::test(migrations = "../../migrations")]
async fn disabled_status_page_returns_404(pool: PgPool) {
    let _org = insert_org(&pool, "Disabled Corp", "disabled-corp", false).await;

    let (status, headers, body) = get_public_status(pool, "disabled-corp").await;
    assert_eq!(status, StatusCode::NOT_FOUND, "body: {body}");
    assert_eq!(
        headers.get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()),
        Some("application/problem+json")
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn unknown_slug_returns_404(pool: PgPool) {
    let (status, headers, body) = get_public_status(pool, "does-not-exist").await;
    assert_eq!(status, StatusCode::NOT_FOUND, "body: {body}");
    assert_eq!(
        headers.get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()),
        Some("application/problem+json")
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn enabled_status_page_sets_cache_control_and_hides_private_monitors(pool: PgPool) {
    let org = insert_org(&pool, "Acme Status", "acme-status", true).await;
    let pub_mon = insert_monitor(&pool, org, "Public API", "up", true).await;
    let _priv_mon = insert_monitor(&pool, org, "Private Admin", "down", false).await;

    // Seed a daily rollup within the last 90 days for the public monitor.
    sqlx::query(
        "INSERT INTO monitor_daily_rollups \
            (monitor_id, organization_id, day, total_checks, successful_checks, avg_latency_ms, p95_latency_ms, downtime_seconds) \
         VALUES ($1, $2, (now() AT TIME ZONE 'UTC')::date - 1, 100, 99, 42, 110, 60)",
    )
    .bind(pub_mon)
    .bind(org)
    .execute(&pool)
    .await
    .unwrap();

    let (status, headers, body) = get_public_status(pool, "acme-status").await;
    assert_eq!(status, StatusCode::OK, "body: {body}");
    assert_eq!(
        headers.get(header::CACHE_CONTROL).and_then(|v| v.to_str().ok()),
        Some("public, s-maxage=30, stale-while-revalidate=60")
    );
    assert_eq!(body["organization"]["name"], "Acme Status");
    assert_eq!(body["organization"]["slug"], "acme-status");
    // Private monitor is down, but only public monitors count toward overall_status.
    assert_eq!(body["overall_status"], "operational");

    let monitors = body["monitors"].as_array().unwrap();
    assert_eq!(monitors.len(), 1);
    assert_eq!(monitors[0]["id"], pub_mon.to_string());
    assert_eq!(monitors[0]["name"], "Public API");
    assert_eq!(monitors[0]["status"], "up");

    let days = monitors[0]["days"].as_array().unwrap();
    assert_eq!(days.len(), 1);
    assert_eq!(days[0]["total_checks"], 100);
    assert_eq!(days[0]["successful_checks"], 99);
}

#[sqlx::test(migrations = "../../migrations")]
async fn private_incident_updates_are_excluded(pool: PgPool) {
    let org = insert_org(&pool, "Incidents Org", "incidents-org", true).await;
    let pub_mon = insert_monitor(&pool, org, "Public API", "down", true).await;
    let priv_mon = insert_monitor(&pool, org, "Internal DB", "down", false).await;

    let pub_inc: Uuid = sqlx::query_scalar(
        "INSERT INTO incidents (organization_id, monitor_id, status, severity, root_cause) \
         VALUES ($1, $2, 'open', 'major', 'HTTP 503') RETURNING id",
    )
    .bind(org)
    .bind(pub_mon)
    .fetch_one(&pool)
    .await
    .unwrap();

    // Incident on a private monitor must never appear.
    let _priv_inc: Uuid = sqlx::query_scalar(
        "INSERT INTO incidents (organization_id, monitor_id, status, severity, root_cause) \
         VALUES ($1, $2, 'open', 'critical', 'Internal error') RETURNING id",
    )
    .bind(org)
    .bind(priv_mon)
    .fetch_one(&pool)
    .await
    .unwrap();

    // Public and private updates on the public incident.
    sqlx::query(
        "INSERT INTO incident_updates (incident_id, organization_id, message, is_public) \
         VALUES ($1, $2, 'Investigating elevated 503s', true), \
                ($1, $2, 'Internal: upstream pod OOMKilled', false)",
    )
    .bind(pub_inc)
    .bind(org)
    .execute(&pool)
    .await
    .unwrap();

    let (status, _headers, body) = get_public_status(pool, "incidents-org").await;
    assert_eq!(status, StatusCode::OK, "body: {body}");

    let incidents = body["incidents"].as_array().unwrap();
    assert_eq!(incidents.len(), 1);
    assert_eq!(incidents[0]["id"], pub_inc.to_string());
    assert_eq!(incidents[0]["root_cause"], "HTTP 503");

    let updates = incidents[0]["updates"].as_array().unwrap();
    assert_eq!(updates.len(), 1);
    assert_eq!(updates[0]["message"], "Investigating elevated 503s");
}

#[sqlx::test(migrations = "../../migrations")]
async fn overall_status_reflects_down_and_degraded_monitors(pool: PgPool) {
    let org = insert_org(&pool, "Status Org", "status-org", true).await;
    let m1 = insert_monitor(&pool, org, "API", "up", true).await;
    let m2 = insert_monitor(&pool, org, "Worker", "up", true).await;

    let (s, _, b) = get_public_status(pool.clone(), "status-org").await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(b["overall_status"], "operational");

    // One degraded -> partial_degradation.
    sqlx::query("UPDATE monitors SET status = 'degraded' WHERE id = $1")
        .bind(m2)
        .execute(&pool)
        .await
        .unwrap();
    let (s, _, b) = get_public_status(pool.clone(), "status-org").await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(b["overall_status"], "partial_degradation");

    // One down -> major_outage (even if another is degraded).
    sqlx::query("UPDATE monitors SET status = 'down' WHERE id = $1")
        .bind(m1)
        .execute(&pool)
        .await
        .unwrap();
    let (s, _, b) = get_public_status(pool, "status-org").await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(b["overall_status"], "major_outage");
}

#[sqlx::test(migrations = "../../migrations")]
async fn admin_can_enable_status_page_developer_403(pool: PgPool) {
    let org = insert_org(&pool, "Toggle Org", "toggle-org", false).await;
    let admin = Uuid::new_v4();
    let developer = Uuid::new_v4();
    add_member(&pool, org, admin, "admin").await;
    add_member(&pool, org, developer, "developer").await;

    let uri = format!("/api/v1/orgs/{org}");

    // Developer is forbidden from toggling status_page_enabled.
    let r = send(
        test_app(pool.clone()),
        Method::PATCH,
        &uri,
        Some(developer),
        Some(json!({ "status_page_enabled": true })),
    )
    .await;
    r.assert_problem(403);

    // Admin can enable it.
    let r = send(
        test_app(pool.clone()),
        Method::PATCH,
        &uri,
        Some(admin),
        Some(json!({ "status_page_enabled": true })),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK, "body: {}", r.body);
    assert_eq!(r.body["status_page_enabled"], true);

    // Public status page now returns 200 OK.
    let (status, _, body) = get_public_status(pool.clone(), "toggle-org").await;
    assert_eq!(status, StatusCode::OK, "body: {body}");

    // Admin can disable it again, returning public status page to 404.
    let r = send(
        test_app(pool.clone()),
        Method::PATCH,
        &uri,
        Some(admin),
        Some(json!({ "status_page_enabled": false })),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK, "body: {}", r.body);
    assert_eq!(r.body["status_page_enabled"], false);

    let (status, _, _) = get_public_status(pool, "toggle-org").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}
