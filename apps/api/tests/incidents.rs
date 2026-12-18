mod common;

use axum::http::{Method, StatusCode};
use common::*;
use serde_json::json;
use sqlx::PgPool;
use uuid::Uuid;

async fn seed_monitor(pool: &PgPool, org_id: Uuid) -> Uuid {
    sqlx::query_scalar(
        "INSERT INTO monitors (organization_id, environment, name, url, interval_sec, status, next_check_at) \
         VALUES ($1, 'production', $2, 'https://example.com/health', 60, 'down', now()) \
         RETURNING id",
    )
    .bind(org_id)
    .bind(format!("mon-{}", Uuid::new_v4()))
    .fetch_one(pool)
    .await
    .unwrap()
}

async fn seed_incident(
    pool: &PgPool,
    org_id: Uuid,
    monitor_id: Uuid,
    status: &str,
    root_cause: Option<&str>,
) -> Uuid {
    let resolved_at_expr = if status == "resolved" { "now()" } else { "NULL" };
    let ack_at_expr = if status == "acknowledged" { "now()" } else { "NULL" };
    let mttr_expr = if status == "resolved" { "60" } else { "NULL" };
    let sql = format!(
        "INSERT INTO incidents (organization_id, monitor_id, status, severity, root_cause, acknowledged_at, resolved_at, mttr_seconds) \
         VALUES ($1, $2, $3, 'major', $4, {ack_at_expr}, {resolved_at_expr}, {mttr_expr}) \
         RETURNING id"
    );
    sqlx::query_scalar(&sql)
        .bind(org_id)
        .bind(monitor_id)
        .bind(status)
        .bind(root_cause)
        .fetch_one(pool)
        .await
        .unwrap()
}

#[sqlx::test(migrations = "../../migrations")]
async fn viewer_can_list_and_get_incidents(pool: PgPool) {
    let org = new_org(&pool).await;
    let viewer = Uuid::new_v4();
    add_member(&pool, org, viewer, "viewer").await;

    let mon1 = seed_monitor(&pool, org).await;
    let mon2 = seed_monitor(&pool, org).await;
    let inc1 = seed_incident(&pool, org, mon1, "open", Some("HTTP 503")).await;
    let inc2 = seed_incident(&pool, org, mon2, "resolved", Some("timeout")).await;

    // List all incidents.
    let list = send(
        test_app(pool.clone()),
        Method::GET,
        &format!("/api/v1/orgs/{org}/incidents"),
        Some(viewer),
        None,
    )
    .await;
    assert_eq!(list.status, StatusCode::OK, "{}", list.body);
    let items = list.body["items"].as_array().unwrap();
    assert_eq!(items.len(), 2);

    // Filter by status and monitor_id.
    let filtered = send(
        test_app(pool.clone()),
        Method::GET,
        &format!("/api/v1/orgs/{org}/incidents?status=open&monitor_id={mon1}"),
        Some(viewer),
        None,
    )
    .await;
    assert_eq!(filtered.status, StatusCode::OK, "{}", filtered.body);
    let f_items = filtered.body["items"].as_array().unwrap();
    assert_eq!(f_items.len(), 1);
    assert_eq!(f_items[0]["id"], inc1.to_string());
    assert_eq!(f_items[0]["status"], "open");
    assert_eq!(f_items[0]["root_cause"], "HTTP 503");

    // Invalid status filter -> 400.
    let bad_status = send(
        test_app(pool.clone()),
        Method::GET,
        &format!("/api/v1/orgs/{org}/incidents?status=bogus"),
        Some(viewer),
        None,
    )
    .await;
    bad_status.assert_problem(400);

    // Invalid monitor_id filter -> 400.
    let bad_mon = send(
        test_app(pool.clone()),
        Method::GET,
        &format!("/api/v1/orgs/{org}/incidents?monitor_id=not-a-uuid"),
        Some(viewer),
        None,
    )
    .await;
    bad_mon.assert_problem(400);

    // Get incident detail includes updates array.
    let detail = send(
        test_app(pool),
        Method::GET,
        &format!("/api/v1/orgs/{org}/incidents/{inc2}"),
        Some(viewer),
        None,
    )
    .await;
    assert_eq!(detail.status, StatusCode::OK, "{}", detail.body);
    assert_eq!(detail.body["id"], inc2.to_string());
    assert_eq!(detail.body["status"], "resolved");
    assert!(detail.body["updates"].as_array().unwrap().is_empty());
}

#[sqlx::test(migrations = "../../migrations")]
async fn viewer_cannot_ack_or_post_update_403(pool: PgPool) {
    let org = new_org(&pool).await;
    let viewer = Uuid::new_v4();
    add_member(&pool, org, viewer, "viewer").await;

    let mon = seed_monitor(&pool, org).await;
    let inc = seed_incident(&pool, org, mon, "open", Some("HTTP 500")).await;

    let ack = send(
        test_app(pool.clone()),
        Method::POST,
        &format!("/api/v1/orgs/{org}/incidents/{inc}/ack"),
        Some(viewer),
        None,
    )
    .await;
    ack.assert_problem(403);

    let upd = send(
        test_app(pool),
        Method::POST,
        &format!("/api/v1/orgs/{org}/incidents/{inc}/updates"),
        Some(viewer),
        Some(json!({ "message": "Investigating" })),
    )
    .await;
    upd.assert_problem(403);
}

#[sqlx::test(migrations = "../../migrations")]
async fn developer_can_ack_open_incident(pool: PgPool) {
    let org = new_org(&pool).await;
    let dev = Uuid::new_v4();
    add_member(&pool, org, dev, "developer").await;

    let mon = seed_monitor(&pool, org).await;
    let inc = seed_incident(&pool, org, mon, "open", Some("timeout")).await;

    let ack1 = send(
        test_app(pool.clone()),
        Method::POST,
        &format!("/api/v1/orgs/{org}/incidents/{inc}/ack"),
        Some(dev),
        None,
    )
    .await;
    assert_eq!(ack1.status, StatusCode::OK, "{}", ack1.body);
    assert_eq!(ack1.body["status"], "acknowledged");
    assert_eq!(ack1.body["acknowledged_by"], dev.to_string());
    assert!(ack1.body["acknowledged_at"].is_string());
    let first_ack_at = ack1.body["acknowledged_at"].as_str().unwrap().to_string();

    // Idempotent second ack by another developer returns 200 and preserves original ack metadata.
    let dev2 = Uuid::new_v4();
    add_member(&pool, org, dev2, "developer").await;
    let ack2 = send(
        test_app(pool),
        Method::POST,
        &format!("/api/v1/orgs/{org}/incidents/{inc}/ack"),
        Some(dev2),
        None,
    )
    .await;
    assert_eq!(ack2.status, StatusCode::OK, "{}", ack2.body);
    assert_eq!(ack2.body["status"], "acknowledged");
    assert_eq!(ack2.body["acknowledged_by"], dev.to_string());
    assert_eq!(ack2.body["acknowledged_at"], first_ack_at);
}

#[sqlx::test(migrations = "../../migrations")]
async fn ack_resolved_incident_returns_409(pool: PgPool) {
    let org = new_org(&pool).await;
    let dev = Uuid::new_v4();
    add_member(&pool, org, dev, "developer").await;

    let mon = seed_monitor(&pool, org).await;
    let inc = seed_incident(&pool, org, mon, "resolved", Some("HTTP 502")).await;

    let ack = send(
        test_app(pool),
        Method::POST,
        &format!("/api/v1/orgs/{org}/incidents/{inc}/ack"),
        Some(dev),
        None,
    )
    .await;
    ack.assert_problem(409);
}

#[sqlx::test(migrations = "../../migrations")]
async fn developer_can_post_public_and_internal_updates(pool: PgPool) {
    let org = new_org(&pool).await;
    let dev = Uuid::new_v4();
    add_member(&pool, org, dev, "developer").await;

    let mon = seed_monitor(&pool, org).await;
    let inc = seed_incident(&pool, org, mon, "open", Some("HTTP 503")).await;

    // Default is_public = true, trims whitespace.
    let u1 = send(
        test_app(pool.clone()),
        Method::POST,
        &format!("/api/v1/orgs/{org}/incidents/{inc}/updates"),
        Some(dev),
        Some(json!({ "message": "  Investigating upstream  " })),
    )
    .await;
    assert_eq!(u1.status, StatusCode::CREATED, "{}", u1.body);
    assert_eq!(u1.body["message"], "Investigating upstream");
    assert_eq!(u1.body["is_public"], true);
    assert_eq!(u1.body["author_id"], dev.to_string());

    // Internal note (is_public = false).
    let u2 = send(
        test_app(pool.clone()),
        Method::POST,
        &format!("/api/v1/orgs/{org}/incidents/{inc}/updates"),
        Some(dev),
        Some(json!({ "message": "Checking DB pool", "is_public": false })),
    )
    .await;
    assert_eq!(u2.status, StatusCode::CREATED, "{}", u2.body);
    assert_eq!(u2.body["message"], "Checking DB pool");
    assert_eq!(u2.body["is_public"], false);

    // Validation: empty message -> 400.
    let empty = send(
        test_app(pool.clone()),
        Method::POST,
        &format!("/api/v1/orgs/{org}/incidents/{inc}/updates"),
        Some(dev),
        Some(json!({ "message": "   " })),
    )
    .await;
    empty.assert_problem(400);

    // Validation: > 2000 chars -> 400.
    let too_long = "x".repeat(2001);
    let over = send(
        test_app(pool.clone()),
        Method::POST,
        &format!("/api/v1/orgs/{org}/incidents/{inc}/updates"),
        Some(dev),
        Some(json!({ "message": too_long })),
    )
    .await;
    over.assert_problem(400);

    // Validation: unknown field -> 400.
    let unknown = send(
        test_app(pool.clone()),
        Method::POST,
        &format!("/api/v1/orgs/{org}/incidents/{inc}/updates"),
        Some(dev),
        Some(json!({ "message": "ok", "extra": 1 })),
    )
    .await;
    unknown.assert_problem(400);

    // Detail returns both updates in chronological order.
    let detail = send(
        test_app(pool),
        Method::GET,
        &format!("/api/v1/orgs/{org}/incidents/{inc}"),
        Some(dev),
        None,
    )
    .await;
    assert_eq!(detail.status, StatusCode::OK, "{}", detail.body);
    let updates = detail.body["updates"].as_array().unwrap();
    assert_eq!(updates.len(), 2);
    assert_eq!(updates[0]["message"], "Investigating upstream");
    assert_eq!(updates[0]["is_public"], true);
    assert_eq!(updates[1]["message"], "Checking DB pool");
    assert_eq!(updates[1]["is_public"], false);
}

#[sqlx::test(migrations = "../../migrations")]
async fn cross_org_incident_is_404(pool: PgPool) {
    let org_a = new_org(&pool).await;
    let org_b = new_org(&pool).await;
    let dev_a = Uuid::new_v4();
    add_member(&pool, org_a, dev_a, "developer").await;

    let mon_b = seed_monitor(&pool, org_b).await;
    let inc_b = seed_incident(&pool, org_b, mon_b, "open", Some("HTTP 500")).await;

    let get = send(
        test_app(pool.clone()),
        Method::GET,
        &format!("/api/v1/orgs/{org_a}/incidents/{inc_b}"),
        Some(dev_a),
        None,
    )
    .await;
    get.assert_problem(404);

    let ack = send(
        test_app(pool.clone()),
        Method::POST,
        &format!("/api/v1/orgs/{org_a}/incidents/{inc_b}/ack"),
        Some(dev_a),
        None,
    )
    .await;
    ack.assert_problem(404);

    let upd = send(
        test_app(pool),
        Method::POST,
        &format!("/api/v1/orgs/{org_a}/incidents/{inc_b}/updates"),
        Some(dev_a),
        Some(json!({ "message": "cross org" })),
    )
    .await;
    upd.assert_problem(404);
}

#[sqlx::test(migrations = "../../migrations")]
async fn cursor_pagination_incidents(pool: PgPool) {
    let org = new_org(&pool).await;
    let viewer = Uuid::new_v4();
    add_member(&pool, org, viewer, "viewer").await;

    let mon = seed_monitor(&pool, org).await;
    // Seed 5 resolved incidents with distinct opened_at timestamps.
    let mut ids_desc = Vec::new();
    for i in 0..5 {
        let id: Uuid = sqlx::query_scalar(
            "INSERT INTO incidents (organization_id, monitor_id, status, severity, opened_at, resolved_at, mttr_seconds) \
             VALUES ($1, $2, 'resolved', 'major', now() + ($3 * interval '1 second'), now() + ($3 * interval '1 second'), 10) \
             RETURNING id",
        )
        .bind(org)
        .bind(mon)
        .bind(i)
        .fetch_one(&pool)
        .await
        .unwrap();
        ids_desc.push(id);
    }
    ids_desc.reverse(); // newest first (opened_at DESC)

    let p1 = send(
        test_app(pool.clone()),
        Method::GET,
        &format!("/api/v1/orgs/{org}/incidents?limit=2"),
        Some(viewer),
        None,
    )
    .await;
    assert_eq!(p1.status, StatusCode::OK, "{}", p1.body);
    let items1 = p1.body["items"].as_array().unwrap();
    assert_eq!(items1.len(), 2);
    assert_eq!(items1[0]["id"], ids_desc[0].to_string());
    assert_eq!(items1[1]["id"], ids_desc[1].to_string());
    let c1 = p1.body["next_cursor"].as_str().unwrap();

    let p2 = send(
        test_app(pool.clone()),
        Method::GET,
        &format!("/api/v1/orgs/{org}/incidents?limit=2&cursor={c1}"),
        Some(viewer),
        None,
    )
    .await;
    assert_eq!(p2.status, StatusCode::OK, "{}", p2.body);
    let items2 = p2.body["items"].as_array().unwrap();
    assert_eq!(items2.len(), 2);
    assert_eq!(items2[0]["id"], ids_desc[2].to_string());
    assert_eq!(items2[1]["id"], ids_desc[3].to_string());
    let c2 = p2.body["next_cursor"].as_str().unwrap();

    let p3 = send(
        test_app(pool),
        Method::GET,
        &format!("/api/v1/orgs/{org}/incidents?limit=2&cursor={c2}"),
        Some(viewer),
        None,
    )
    .await;
    assert_eq!(p3.status, StatusCode::OK, "{}", p3.body);
    let items3 = p3.body["items"].as_array().unwrap();
    assert_eq!(items3.len(), 1);
    assert_eq!(items3[0]["id"], ids_desc[4].to_string());
    assert!(p3.body["next_cursor"].is_null());
}
