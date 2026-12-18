mod common;

use axum::{
    body::Body,
    http::{header, Method, Request, StatusCode},
    Router,
};
use common::*;
use http_body_util::BodyExt;
use serde_json::{json, Value};
use sqlx::PgPool;
use tower::ServiceExt;
use uuid::Uuid;

async fn send_with_key(
    app: Router,
    method: Method,
    uri: &str,
    user: Uuid,
    idempotency_key: Option<&str>,
    body: Option<Value>,
) -> Resp {
    let mut req = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::AUTHORIZATION, format!("Bearer {}", good_token(user)));
    if let Some(k) = idempotency_key {
        req = req.header("Idempotency-Key", k);
    }
    let body = match body {
        Some(b) => {
            req = req.header(header::CONTENT_TYPE, "application/json");
            Body::from(b.to_string())
        }
        None => Body::empty(),
    };
    let res = app.oneshot(req.body(body).unwrap()).await.unwrap();
    let status = res.status();
    let content_type = res
        .headers()
        .get(header::CONTENT_TYPE)
        .map(|v| v.to_str().unwrap().to_string());
    let bytes = res.into_body().collect().await.unwrap().to_bytes();
    let body = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    Resp {
        status,
        content_type,
        body,
    }
}

async fn seed_endpoint(pool: &PgPool, org_id: Uuid, url: &str) -> Uuid {
    sqlx::query_scalar(
        "INSERT INTO webhook_endpoints (organization_id, environment, url, subscribed_events, secret_encrypted) \
         VALUES ($1, 'production', $2, ARRAY['incident.opened'], $3) \
         RETURNING id",
    )
    .bind(org_id)
    .bind(url)
    .bind(b"encrypted-secret".as_slice())
    .fetch_one(pool)
    .await
    .unwrap()
}

async fn seed_event(pool: &PgPool, org_id: Uuid, event_type: &str) -> Uuid {
    sqlx::query_scalar(
        "INSERT INTO webhook_events (organization_id, environment, type, payload) \
         VALUES ($1, 'production', $2, '{}'::jsonb) \
         RETURNING id",
    )
    .bind(org_id)
    .bind(event_type)
    .fetch_one(pool)
    .await
    .unwrap()
}

async fn seed_delivery(
    pool: &PgPool,
    org_id: Uuid,
    event_id: Uuid,
    endpoint_id: Uuid,
    status: &str,
) -> Uuid {
    sqlx::query_scalar(
        "INSERT INTO webhook_deliveries \
         (organization_id, event_id, endpoint_id, status, attempt_count, last_http_status, last_latency_ms) \
         VALUES ($1, $2, $3, $4, 1, 500, 120) \
         RETURNING id",
    )
    .bind(org_id)
    .bind(event_id)
    .bind(endpoint_id)
    .bind(status)
    .fetch_one(pool)
    .await
    .unwrap()
}

#[sqlx::test(migrations = "../../migrations")]
async fn replay_with_same_idempotency_key_returns_cached_response_without_duplicate(
    pool: PgPool,
) {
    let org = new_org(&pool).await;
    let dev = Uuid::new_v4();
    add_member(&pool, org, dev, "developer").await;

    let ep = seed_endpoint(&pool, org, "https://hooks.example.com/idem").await;
    let ev = seed_event(&pool, org, "incident.opened").await;
    let orig = seed_delivery(&pool, org, ev, ep, "dead_letter").await;

    // Empty or >255 idempotency key -> 400
    let empty_key = send_with_key(
        test_app(pool.clone()),
        Method::POST,
        &format!("/api/v1/orgs/{org}/deliveries/{orig}/replay"),
        dev,
        Some(""),
        None,
    )
    .await;
    empty_key.assert_problem(400);

    let too_long = "a".repeat(256);
    let long_key = send_with_key(
        test_app(pool.clone()),
        Method::POST,
        &format!("/api/v1/orgs/{org}/deliveries/{orig}/replay"),
        dev,
        Some(&too_long),
        None,
    )
    .await;
    long_key.assert_problem(400);

    // First single replay with Idempotency-Key
    let first = send_with_key(
        test_app(pool.clone()),
        Method::POST,
        &format!("/api/v1/orgs/{org}/deliveries/{orig}/replay"),
        dev,
        Some("single-key-1"),
        None,
    )
    .await;
    assert_eq!(first.status, StatusCode::ACCEPTED, "{}", first.body);

    // Second single replay with same Idempotency-Key
    let second = send_with_key(
        test_app(pool.clone()),
        Method::POST,
        &format!("/api/v1/orgs/{org}/deliveries/{orig}/replay"),
        dev,
        Some("single-key-1"),
        None,
    )
    .await;
    assert_eq!(second.status, StatusCode::ACCEPTED, "{}", second.body);
    assert_eq!(first.body, second.body);

    let replay_count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM webhook_deliveries WHERE organization_id = $1 AND is_replay = true",
    )
    .bind(org)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(replay_count, 1);

    let audit_count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM audit_logs WHERE organization_id = $1 AND action = 'REPLAY'",
    )
    .bind(org)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(audit_count, 1);

    // Bulk replay with Idempotency-Key
    let bulk_first = send_with_key(
        test_app(pool.clone()),
        Method::POST,
        &format!("/api/v1/orgs/{org}/deliveries/bulk-replay"),
        dev,
        Some("bulk-key-1"),
        Some(json!({})),
    )
    .await;
    assert_eq!(bulk_first.status, StatusCode::ACCEPTED, "{}", bulk_first.body);
    assert_eq!(bulk_first.body["enqueued_count"], 1);

    let bulk_second = send_with_key(
        test_app(pool.clone()),
        Method::POST,
        &format!("/api/v1/orgs/{org}/deliveries/bulk-replay"),
        dev,
        Some("bulk-key-1"),
        Some(json!({})),
    )
    .await;
    assert_eq!(bulk_second.status, StatusCode::ACCEPTED, "{}", bulk_second.body);
    assert_eq!(bulk_first.body, bulk_second.body);

    let total_replays: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM webhook_deliveries WHERE organization_id = $1 AND is_replay = true",
    )
    .bind(org)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(total_replays, 2);
}

#[sqlx::test(migrations = "../../migrations")]
async fn same_key_different_payload_returns_409(pool: PgPool) {
    let org = new_org(&pool).await;
    let dev = Uuid::new_v4();
    add_member(&pool, org, dev, "developer").await;

    let ep = seed_endpoint(&pool, org, "https://hooks.example.com/conflict").await;
    let ev = seed_event(&pool, org, "incident.opened").await;
    let d1 = seed_delivery(&pool, org, ev, ep, "dead_letter").await;
    let d2 = seed_delivery(&pool, org, ev, ep, "dead_letter").await;

    // Bulk replay with payload A
    let first = send_with_key(
        test_app(pool.clone()),
        Method::POST,
        &format!("/api/v1/orgs/{org}/deliveries/bulk-replay"),
        dev,
        Some("conflict-bulk"),
        Some(json!({ "since_hours": 1 })),
    )
    .await;
    assert_eq!(first.status, StatusCode::ACCEPTED, "{}", first.body);

    // Same key with different payload B -> 409
    let conflict_body = send_with_key(
        test_app(pool.clone()),
        Method::POST,
        &format!("/api/v1/orgs/{org}/deliveries/bulk-replay"),
        dev,
        Some("conflict-bulk"),
        Some(json!({ "since_hours": 2 })),
    )
    .await;
    conflict_body.assert_problem(409);

    // Single replay on d1, then same key on d2 (different path) -> 409
    let single = send_with_key(
        test_app(pool.clone()),
        Method::POST,
        &format!("/api/v1/orgs/{org}/deliveries/{d1}/replay"),
        dev,
        Some("conflict-path"),
        None,
    )
    .await;
    assert_eq!(single.status, StatusCode::ACCEPTED, "{}", single.body);

    let conflict_path = send_with_key(
        test_app(pool.clone()),
        Method::POST,
        &format!("/api/v1/orgs/{org}/deliveries/{d2}/replay"),
        dev,
        Some("conflict-path"),
        None,
    )
    .await;
    conflict_path.assert_problem(409);
}

#[sqlx::test(migrations = "../../migrations")]
async fn expired_idempotency_key_is_reexecuted(pool: PgPool) {
    let org = new_org(&pool).await;
    let dev = Uuid::new_v4();
    add_member(&pool, org, dev, "developer").await;

    let ep = seed_endpoint(&pool, org, "https://hooks.example.com/expired").await;
    let ev = seed_event(&pool, org, "incident.opened").await;
    let orig = seed_delivery(&pool, org, ev, ep, "dead_letter").await;

    let first = send_with_key(
        test_app(pool.clone()),
        Method::POST,
        &format!("/api/v1/orgs/{org}/deliveries/{orig}/replay"),
        dev,
        Some("exp-key"),
        None,
    )
    .await;
    assert_eq!(first.status, StatusCode::ACCEPTED, "{}", first.body);

    // Expire the idempotency key
    sqlx::query(
        "UPDATE idempotency_keys SET expires_at = now() - interval '1 minute' \
         WHERE organization_id = $1 AND key = 'exp-key'",
    )
    .bind(org)
    .execute(&pool)
    .await
    .unwrap();

    // Re-executing with the same key should create a new replay
    let second = send_with_key(
        test_app(pool.clone()),
        Method::POST,
        &format!("/api/v1/orgs/{org}/deliveries/{orig}/replay"),
        dev,
        Some("exp-key"),
        None,
    )
    .await;
    assert_eq!(second.status, StatusCode::ACCEPTED, "{}", second.body);
    assert_ne!(first.body["id"], second.body["id"]);

    let replay_count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM webhook_deliveries WHERE organization_id = $1 AND is_replay = true",
    )
    .bind(org)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(replay_count, 2);
}
