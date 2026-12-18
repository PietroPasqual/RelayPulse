mod common;

use axum::http::{Method, StatusCode};
use common::*;
use serde_json::{json, Value};
use sqlx::{PgPool, Row};
use uuid::Uuid;

async fn seed_endpoint(pool: &PgPool, org_id: Uuid, url: &str) -> Uuid {
    sqlx::query_scalar(
        "INSERT INTO webhook_endpoints (organization_id, environment, url, subscribed_events, secret_encrypted) \
         VALUES ($1, 'production', $2, ARRAY['incident.opened', 'incident.resolved'], $3) \
         RETURNING id",
    )
    .bind(org_id)
    .bind(url)
    .bind(b"encrypted-secret".as_slice())
    .fetch_one(pool)
    .await
    .unwrap()
}

async fn seed_event(pool: &PgPool, org_id: Uuid, event_type: &str, payload: Value) -> Uuid {
    sqlx::query_scalar(
        "INSERT INTO webhook_events (organization_id, environment, type, payload) \
         VALUES ($1, 'production', $2, $3) \
         RETURNING id",
    )
    .bind(org_id)
    .bind(event_type)
    .bind(payload)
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
    created_offset_secs: i64,
) -> Uuid {
    sqlx::query_scalar(
        "INSERT INTO webhook_deliveries \
         (organization_id, event_id, endpoint_id, status, attempt_count, last_http_status, last_latency_ms, created_at, updated_at) \
         VALUES ($1, $2, $3, $4, 1, 500, 120, now() + ($5::bigint * interval '1 second'), now()) \
         RETURNING id",
    )
    .bind(org_id)
    .bind(event_id)
    .bind(endpoint_id)
    .bind(status)
    .bind(created_offset_secs)
    .fetch_one(pool)
    .await
    .unwrap()
}

async fn seed_attempt(
    pool: &PgPool,
    org_id: Uuid,
    delivery_id: Uuid,
    attempt_number: i32,
    response_status: Option<i32>,
    body_preview: Option<&str>,
    error_reason: Option<&str>,
) {
    sqlx::query(
        "INSERT INTO webhook_delivery_attempts \
         (organization_id, delivery_id, attempt_number, request_headers, response_status, response_headers, response_body_preview, latency_ms, error_reason) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, 45, $8)",
    )
    .bind(org_id)
    .bind(delivery_id)
    .bind(attempt_number)
    .bind(json!({"X-RelayPulse-Signature": "t=123,v1=abc"}))
    .bind(response_status)
    .bind(json!({"content-type": "text/plain"}))
    .bind(body_preview)
    .bind(error_reason)
    .execute(pool)
    .await
    .unwrap();
}

#[sqlx::test(migrations = "../../migrations")]
async fn viewer_can_list_and_inspect_deliveries(pool: PgPool) {
    let org = new_org(&pool).await;
    let viewer = Uuid::new_v4();
    add_member(&pool, org, viewer, "viewer").await;

    let ep1 = seed_endpoint(&pool, org, "https://hooks.example.com/a").await;
    let ep2 = seed_endpoint(&pool, org, "https://hooks.example.com/b").await;

    let ev1 = seed_event(
        &pool,
        org,
        "incident.opened",
        json!({"incident_id": "inc-1"}),
    )
    .await;
    let ev2 = seed_event(
        &pool,
        org,
        "incident.resolved",
        json!({"incident_id": "inc-2"}),
    )
    .await;

    let d1 = seed_delivery(&pool, org, ev1, ep1, "dead_letter", 0).await;
    let d2 = seed_delivery(&pool, org, ev2, ep2, "delivered", 10).await;

    seed_attempt(&pool, org, d1, 2, Some(503), Some("unavailable"), Some("upstream 503")).await;
    seed_attempt(&pool, org, d1, 1, None, None, Some("connection timeout")).await;

    // List all
    let list = send(
        test_app(pool.clone()),
        Method::GET,
        &format!("/api/v1/orgs/{org}/deliveries"),
        Some(viewer),
        None,
    )
    .await;
    assert_eq!(list.status, StatusCode::OK, "{}", list.body);
    let items = list.body["items"].as_array().unwrap();
    assert_eq!(items.len(), 2);
    // Ordered by created_at DESC
    assert_eq!(items[0]["id"], d2.to_string());
    assert_eq!(items[0]["event_type"], "incident.resolved");
    assert_eq!(items[0]["endpoint_url"], "https://hooks.example.com/b");
    assert_eq!(items[1]["id"], d1.to_string());
    assert_eq!(items[1]["event_type"], "incident.opened");
    assert_eq!(items[1]["endpoint_url"], "https://hooks.example.com/a");

    // Filter by status, event_type, endpoint_id
    let filtered = send(
        test_app(pool.clone()),
        Method::GET,
        &format!(
            "/api/v1/orgs/{org}/deliveries?status=dead_letter&event_type=incident.opened&endpoint_id={ep1}"
        ),
        Some(viewer),
        None,
    )
    .await;
    assert_eq!(filtered.status, StatusCode::OK, "{}", filtered.body);
    let f_items = filtered.body["items"].as_array().unwrap();
    assert_eq!(f_items.len(), 1);
    assert_eq!(f_items[0]["id"], d1.to_string());

    // Invalid status & endpoint_id -> 400
    let bad_status = send(
        test_app(pool.clone()),
        Method::GET,
        &format!("/api/v1/orgs/{org}/deliveries?status=bogus"),
        Some(viewer),
        None,
    )
    .await;
    bad_status.assert_problem(400);

    let bad_ep = send(
        test_app(pool.clone()),
        Method::GET,
        &format!("/api/v1/orgs/{org}/deliveries?endpoint_id=not-a-uuid"),
        Some(viewer),
        None,
    )
    .await;
    bad_ep.assert_problem(400);

    // Inspect single delivery
    let detail = send(
        test_app(pool.clone()),
        Method::GET,
        &format!("/api/v1/orgs/{org}/deliveries/{d1}"),
        Some(viewer),
        None,
    )
    .await;
    assert_eq!(detail.status, StatusCode::OK, "{}", detail.body);
    assert_eq!(detail.body["id"], d1.to_string());
    assert_eq!(detail.body["event"]["id"], ev1.to_string());
    assert_eq!(detail.body["event"]["type"], "incident.opened");
    assert_eq!(detail.body["event"]["payload"]["incident_id"], "inc-1");
    let attempts = detail.body["attempts"].as_array().unwrap();
    assert_eq!(attempts.len(), 2);
    assert_eq!(attempts[0]["attempt_number"], 1);
    assert_eq!(attempts[0]["error_reason"], "connection timeout");
    assert_eq!(attempts[1]["attempt_number"], 2);
    assert_eq!(attempts[1]["response_status"], 503);
    assert_eq!(attempts[1]["response_body_preview"], "unavailable");
}

#[sqlx::test(migrations = "../../migrations")]
async fn viewer_cannot_replay_403(pool: PgPool) {
    let org = new_org(&pool).await;
    let viewer = Uuid::new_v4();
    add_member(&pool, org, viewer, "viewer").await;

    let ep = seed_endpoint(&pool, org, "https://hooks.example.com/a").await;
    let ev = seed_event(&pool, org, "incident.opened", json!({})).await;
    let d = seed_delivery(&pool, org, ev, ep, "dead_letter", 0).await;

    let single = send(
        test_app(pool.clone()),
        Method::POST,
        &format!("/api/v1/orgs/{org}/deliveries/{d}/replay"),
        Some(viewer),
        None,
    )
    .await;
    single.assert_problem(403);

    let bulk = send(
        test_app(pool.clone()),
        Method::POST,
        &format!("/api/v1/orgs/{org}/deliveries/bulk-replay"),
        Some(viewer),
        Some(json!({})),
    )
    .await;
    bulk.assert_problem(403);
}

#[sqlx::test(migrations = "../../migrations")]
async fn developer_replays_single_delivery(pool: PgPool) {
    let org = new_org(&pool).await;
    let dev = Uuid::new_v4();
    add_member(&pool, org, dev, "developer").await;

    let ep = seed_endpoint(&pool, org, "https://hooks.example.com/replay").await;
    let ev = seed_event(&pool, org, "monitor.degraded", json!({"monitor": "api"})).await;
    let orig = seed_delivery(&pool, org, ev, ep, "dead_letter", 0).await;

    let res = send(
        test_app(pool.clone()),
        Method::POST,
        &format!("/api/v1/orgs/{org}/deliveries/{orig}/replay"),
        Some(dev),
        None,
    )
    .await;
    assert_eq!(res.status, StatusCode::ACCEPTED, "{}", res.body);

    let replay_id: Uuid = res.body["id"].as_str().unwrap().parse().unwrap();
    assert_ne!(replay_id, orig);
    assert_eq!(res.body["status"], "pending");
    assert_eq!(res.body["is_replay"], true);
    assert_eq!(res.body["replayed_from_id"], orig.to_string());
    assert_eq!(res.body["event_id"], ev.to_string());
    assert_eq!(res.body["endpoint_id"], ep.to_string());
    assert_eq!(res.body["event_type"], "monitor.degraded");
    assert_eq!(res.body["endpoint_url"], "https://hooks.example.com/replay");

    let row = sqlx::query(
        "SELECT status, is_replay, replayed_from_id, event_id, endpoint_id \
         FROM webhook_deliveries WHERE id = $1",
    )
    .bind(replay_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(row.get::<String, _>("status"), "pending");
    assert!(row.get::<bool, _>("is_replay"));
    assert_eq!(row.get::<Option<Uuid>, _>("replayed_from_id"), Some(orig));
    assert_eq!(row.get::<Uuid, _>("event_id"), ev);
    assert_eq!(row.get::<Uuid, _>("endpoint_id"), ep);
}

#[sqlx::test(migrations = "../../migrations")]
async fn bulk_replay_enqueues_dead_letter_and_caps_at_500(pool: PgPool) {
    let org = new_org(&pool).await;
    let dev = Uuid::new_v4();
    add_member(&pool, org, dev, "developer").await;

    let ep1 = seed_endpoint(&pool, org, "https://hooks.example.com/1").await;
    let ep2 = seed_endpoint(&pool, org, "https://hooks.example.com/2").await;
    let ev1 = seed_event(&pool, org, "incident.opened", json!({"n": 1})).await;
    let ev2 = seed_event(&pool, org, "incident.resolved", json!({"n": 2})).await;

    // Seed 505 dead_letter deliveries for ep1/ev1
    sqlx::query(
        "INSERT INTO webhook_deliveries (organization_id, event_id, endpoint_id, status, created_at) \
         SELECT $1, $2, $3, 'dead_letter', now() - (g * interval '1 second') \
         FROM generate_series(1, 505) AS g",
    )
    .bind(org)
    .bind(ev1)
    .bind(ep1)
    .execute(&pool)
    .await
    .unwrap();

    // Seed 1 delivered delivery (must not be replayed)
    let delivered_id = seed_delivery(&pool, org, ev1, ep1, "delivered", 0).await;

    // Validation checks
    let bad_since = send(
        test_app(pool.clone()),
        Method::POST,
        &format!("/api/v1/orgs/{org}/deliveries/bulk-replay"),
        Some(dev),
        Some(json!({ "since_hours": 0 })),
    )
    .await;
    bad_since.assert_problem(400);

    let unknown = send(
        test_app(pool.clone()),
        Method::POST,
        &format!("/api/v1/orgs/{org}/deliveries/bulk-replay"),
        Some(dev),
        Some(json!({ "extra": true })),
    )
    .await;
    unknown.assert_problem(400);

    // Bulk replay without filters -> caps at 500
    let res = send(
        test_app(pool.clone()),
        Method::POST,
        &format!("/api/v1/orgs/{org}/deliveries/bulk-replay"),
        Some(dev),
        Some(json!({})),
    )
    .await;
    assert_eq!(res.status, StatusCode::ACCEPTED, "{}", res.body);
    assert_eq!(res.body["enqueued_count"], 500);
    let ids = res.body["delivery_ids"].as_array().unwrap();
    assert_eq!(ids.len(), 500);

    let replay_count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM webhook_deliveries WHERE organization_id = $1 AND is_replay = true AND status = 'pending'",
    )
    .bind(org)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(replay_count, 500);

    let replayed_delivered: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM webhook_deliveries WHERE replayed_from_id = $1",
    )
    .bind(delivered_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(replayed_delivered, 0);

    // Filtered bulk replay by endpoint_id, event_type, since_hours
    let recent_ep2 = seed_delivery(&pool, org, ev2, ep2, "dead_letter", 0).await;
    let old_ep2 = seed_delivery(&pool, org, ev2, ep2, "dead_letter", -10 * 3600).await;

    let filtered = send(
        test_app(pool.clone()),
        Method::POST,
        &format!("/api/v1/orgs/{org}/deliveries/bulk-replay"),
        Some(dev),
        Some(json!({
            "endpoint_id": ep2,
            "event_type": "incident.resolved",
            "since_hours": 2
        })),
    )
    .await;
    assert_eq!(filtered.status, StatusCode::ACCEPTED, "{}", filtered.body);
    assert_eq!(filtered.body["enqueued_count"], 1);
    let f_id: Uuid = filtered.body["delivery_ids"][0].as_str().unwrap().parse().unwrap();
    let from_id: Uuid = sqlx::query_scalar(
        "SELECT replayed_from_id FROM webhook_deliveries WHERE id = $1",
    )
    .bind(f_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(from_id, recent_ep2);
    assert_ne!(from_id, old_ep2);
}

#[sqlx::test(migrations = "../../migrations")]
async fn cross_org_delivery_is_404(pool: PgPool) {
    let org_a = new_org(&pool).await;
    let org_b = new_org(&pool).await;
    let dev_b = Uuid::new_v4();
    add_member(&pool, org_b, dev_b, "developer").await;

    let ep_a = seed_endpoint(&pool, org_a, "https://hooks.example.com/a").await;
    let ev_a = seed_event(&pool, org_a, "incident.opened", json!({})).await;
    let d_a = seed_delivery(&pool, org_a, ev_a, ep_a, "dead_letter", 0).await;

    let get_res = send(
        test_app(pool.clone()),
        Method::GET,
        &format!("/api/v1/orgs/{org_b}/deliveries/{d_a}"),
        Some(dev_b),
        None,
    )
    .await;
    get_res.assert_problem(404);

    let replay_res = send(
        test_app(pool.clone()),
        Method::POST,
        &format!("/api/v1/orgs/{org_b}/deliveries/{d_a}/replay"),
        Some(dev_b),
        None,
    )
    .await;
    replay_res.assert_problem(404);
}

#[sqlx::test(migrations = "../../migrations")]
async fn cursor_pagination_deliveries(pool: PgPool) {
    let org = new_org(&pool).await;
    let viewer = Uuid::new_v4();
    add_member(&pool, org, viewer, "viewer").await;

    let ep = seed_endpoint(&pool, org, "https://hooks.example.com/page").await;
    let ev = seed_event(&pool, org, "incident.opened", json!({})).await;

    let mut seeded = Vec::new();
    for i in 0..5 {
        seeded.push(seed_delivery(&pool, org, ev, ep, "delivered", i * 10).await);
    }
    // Expected order: newest first (i=4 down to i=0)
    seeded.reverse();

    let mut collected = Vec::new();
    let mut cursor: Option<String> = None;
    let mut pages = 0;
    loop {
        let uri = match &cursor {
            Some(c) => format!("/api/v1/orgs/{org}/deliveries?limit=2&cursor={c}"),
            None => format!("/api/v1/orgs/{org}/deliveries?limit=2"),
        };
        let res = send(
            test_app(pool.clone()),
            Method::GET,
            &uri,
            Some(viewer),
            None,
        )
        .await;
        assert_eq!(res.status, StatusCode::OK, "{}", res.body);
        for item in res.body["items"].as_array().unwrap() {
            collected.push(item["id"].as_str().unwrap().parse::<Uuid>().unwrap());
        }
        pages += 1;
        cursor = res.body["next_cursor"].as_str().map(str::to_string);
        if cursor.is_none() {
            break;
        }
    }
    assert_eq!(pages, 3);
    assert_eq!(collected, seeded);

    let bad_cursor = send(
        test_app(pool.clone()),
        Method::GET,
        &format!("/api/v1/orgs/{org}/deliveries?cursor=not-hex"),
        Some(viewer),
        None,
    )
    .await;
    bad_cursor.assert_problem(400);
}
