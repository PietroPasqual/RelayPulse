mod common;

use axum::http::{Method, StatusCode};
use common::*;
use relaypulse_api::checker::CheckResult;
use relaypulse_api::db::with_worker;
use relaypulse_api::monitor_state::{Outcome, Transition};
use relaypulse_api::rbac::Env;
use relaypulse_api::scheduler::persist_result;
use relaypulse_api::webhook_events::{emit_event, API_VERSION};
use serde_json::{json, Value};
use sqlx::{PgPool, Row};
use uuid::Uuid;

async fn insert_endpoint(
    pool: &PgPool,
    org_id: Uuid,
    env: &str,
    status: &str,
    events: &[&str],
) -> Uuid {
    let ev_vec: Vec<String> = events.iter().map(|s| (*s).to_string()).collect();
    sqlx::query_scalar(
        "INSERT INTO webhook_endpoints \
         (organization_id, environment, url, subscribed_events, secret_encrypted, status) \
         VALUES ($1, $2, $3, $4, $5, $6) RETURNING id",
    )
    .bind(org_id)
    .bind(env)
    .bind(format!("https://hooks.example.com/{}", Uuid::new_v4()))
    .bind(&ev_vec)
    .bind(b"encrypted-secret".as_slice())
    .bind(status)
    .fetch_one(pool)
    .await
    .unwrap()
}

async fn seed_monitor(
    pool: &PgPool,
    org_id: Uuid,
    env: &str,
    failure_threshold: i32,
    recovery_threshold: i32,
) -> Uuid {
    sqlx::query_scalar(
        "INSERT INTO monitors (
            organization_id, environment, name, url, interval_sec,
            status, next_check_at, failure_threshold, recovery_threshold, degraded_threshold
         )
         VALUES ($1, $2, $3, 'https://api.example.com/health', 60, 'up', now(), $4, $5, 1)
         RETURNING id",
    )
    .bind(org_id)
    .bind(env)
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

fn degraded_result() -> CheckResult {
    CheckResult {
        outcome: Outcome::Degraded,
        http_status: Some(200),
        latency_ms: Some(2500),
        dns_ms: Some(5),
        tls_ms: None,
        ttfb_ms: Some(2450),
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

#[sqlx::test(migrations = "../../migrations")]
async fn fanout_targets_only_matching_org_env_and_subscribed_active_endpoints(pool: PgPool) {
    let org_a = new_org(&pool).await;
    let org_b = new_org(&pool).await;

    let ep_match = insert_endpoint(&pool, org_a, "production", "active", &["incident.opened"]).await;
    let _ep_wrong_env = insert_endpoint(&pool, org_a, "staging", "active", &["incident.opened"]).await;
    let _ep_wrong_event =
        insert_endpoint(&pool, org_a, "production", "active", &["incident.resolved"]).await;
    let _ep_other_org =
        insert_endpoint(&pool, org_b, "production", "active", &["incident.opened"]).await;

    let mut tx = with_worker(&pool).await.unwrap();
    let event_id = emit_event(
        &mut tx,
        org_a,
        Env::Production,
        "incident.opened",
        json!({ "incident_id": Uuid::new_v4() }),
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();

    let evt_row = sqlx::query(
        "SELECT id, organization_id, environment, type, payload FROM webhook_events WHERE id = $1",
    )
    .bind(event_id)
    .fetch_one(&pool)
    .await
    .unwrap();

    assert_eq!(evt_row.get::<Uuid, _>("organization_id"), org_a);
    assert_eq!(evt_row.get::<String, _>("environment"), "production");
    assert_eq!(evt_row.get::<String, _>("type"), "incident.opened");
    let payload: Value = evt_row.get("payload");
    assert_eq!(payload["event_id"], event_id.to_string());
    assert_eq!(payload["type"], "incident.opened");
    assert_eq!(payload["api_version"], API_VERSION);
    assert!(payload["occurred_at"].is_string());
    assert_eq!(payload["organization_id"], org_a.to_string());
    assert_eq!(payload["environment"], "production");
    assert!(payload["data"]["incident_id"].is_string());

    let deliveries: Vec<(Uuid, Uuid, String)> = sqlx::query_as(
        "SELECT organization_id, endpoint_id, status FROM webhook_deliveries WHERE event_id = $1",
    )
    .bind(event_id)
    .fetch_all(&pool)
    .await
    .unwrap();

    assert_eq!(deliveries.len(), 1);
    assert_eq!(deliveries[0].0, org_a);
    assert_eq!(deliveries[0].1, ep_match);
    assert_eq!(deliveries[0].2, "pending");
}

#[sqlx::test(migrations = "../../migrations")]
async fn incident_opened_and_resolved_emit_events(pool: PgPool) {
    let org = new_org(&pool).await;
    let ep = insert_endpoint(
        &pool,
        org,
        "production",
        "active",
        &["incident.opened", "incident.resolved", "monitor.degraded"],
    )
    .await;
    let monitor_id = seed_monitor(&pool, org, "production", 2, 2).await;

    // Degraded check emits monitor.degraded.
    let t_deg = persist_result(&pool, monitor_id, &degraded_result())
        .await
        .unwrap();
    assert_eq!(t_deg, Some(Transition::BecameDegraded));

    // Two consecutive failures open an incident and emit incident.opened once.
    persist_result(&pool, monitor_id, &http_fail_result(503))
        .await
        .unwrap();
    let t_open = persist_result(&pool, monitor_id, &http_fail_result(503))
        .await
        .unwrap();
    assert_eq!(t_open, Some(Transition::OpenedDown));

    // Extra failure while already down must not emit another incident.opened.
    let t_none = persist_result(&pool, monitor_id, &http_fail_result(503))
        .await
        .unwrap();
    assert_eq!(t_none, Some(Transition::None));

    // Two consecutive successes resolve the incident and emit incident.resolved.
    persist_result(&pool, monitor_id, &up_result()).await.unwrap();
    let t_rec = persist_result(&pool, monitor_id, &up_result()).await.unwrap();
    assert_eq!(t_rec, Some(Transition::Recovered));

    let events: Vec<(String, Value)> = sqlx::query_as(
        "SELECT type, payload FROM webhook_events WHERE organization_id = $1 ORDER BY created_at ASC",
    )
    .bind(org)
    .fetch_all(&pool)
    .await
    .unwrap();

    let types: Vec<&str> = events.iter().map(|(t, _)| t.as_str()).collect();
    assert_eq!(
        types,
        vec!["monitor.degraded", "incident.opened", "incident.resolved"]
    );

    assert_eq!(
        events[0].1["data"]["monitor_id"],
        monitor_id.to_string()
    );
    assert_eq!(
        events[1].1["data"]["monitor_id"],
        monitor_id.to_string()
    );
    assert!(events[1].1["data"]["incident_id"].is_string());
    assert_eq!(events[1].1["data"]["root_cause"], "HTTP 503");

    assert_eq!(
        events[2].1["data"]["incident_id"],
        events[1].1["data"]["incident_id"]
    );
    assert_eq!(
        events[2].1["data"]["monitor_id"],
        monitor_id.to_string()
    );
    assert!(events[2].1["data"]["mttr_seconds"].is_i64());

    let delivery_count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM webhook_deliveries WHERE endpoint_id = $1 AND status = 'pending'",
    )
    .bind(ep)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(delivery_count, 3);
}

#[sqlx::test(migrations = "../../migrations")]
async fn incident_ack_and_update_emit_events(pool: PgPool) {
    let org = new_org(&pool).await;
    let dev = Uuid::new_v4();
    let dev2 = Uuid::new_v4();
    add_member(&pool, org, dev, "developer").await;
    add_member(&pool, org, dev2, "developer").await;

    let ep = insert_endpoint(
        &pool,
        org,
        "staging",
        "active",
        &["incident.acknowledged", "incident.updated"],
    )
    .await;
    let monitor_id = seed_monitor(&pool, org, "staging", 1, 1).await;
    let incident_id: Uuid = sqlx::query_scalar(
        "INSERT INTO incidents (organization_id, monitor_id, status, root_cause) \
         VALUES ($1, $2, 'open', 'HTTP 502') RETURNING id",
    )
    .bind(org)
    .bind(monitor_id)
    .fetch_one(&pool)
    .await
    .unwrap();

    let ack1 = send(
        test_app(pool.clone()),
        Method::POST,
        &format!("/api/v1/orgs/{org}/incidents/{incident_id}/ack"),
        Some(dev),
        None,
    )
    .await;
    assert_eq!(ack1.status, StatusCode::OK, "{}", ack1.body);

    // Idempotent second ack must not emit a duplicate event.
    let ack2 = send(
        test_app(pool.clone()),
        Method::POST,
        &format!("/api/v1/orgs/{org}/incidents/{incident_id}/ack"),
        Some(dev2),
        None,
    )
    .await;
    assert_eq!(ack2.status, StatusCode::OK, "{}", ack2.body);

    let upd = send(
        test_app(pool.clone()),
        Method::POST,
        &format!("/api/v1/orgs/{org}/incidents/{incident_id}/updates"),
        Some(dev),
        Some(json!({ "message": "Investigating upstream", "is_public": true })),
    )
    .await;
    assert_eq!(upd.status, StatusCode::CREATED, "{}", upd.body);

    let events: Vec<(String, String, Value)> = sqlx::query_as(
        "SELECT type, environment, payload FROM webhook_events \
         WHERE organization_id = $1 ORDER BY created_at ASC",
    )
    .bind(org)
    .fetch_all(&pool)
    .await
    .unwrap();

    assert_eq!(events.len(), 2);
    assert_eq!(events[0].0, "incident.acknowledged");
    assert_eq!(events[0].1, "staging");
    assert_eq!(events[0].2["data"]["incident_id"], incident_id.to_string());
    assert_eq!(events[0].2["data"]["acknowledged_by"], dev.to_string());

    assert_eq!(events[1].0, "incident.updated");
    assert_eq!(events[1].1, "staging");
    assert_eq!(events[1].2["data"]["incident_id"], incident_id.to_string());
    assert_eq!(events[1].2["data"]["message"], "Investigating upstream");
    assert_eq!(events[1].2["data"]["is_public"], true);

    let delivery_count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM webhook_deliveries WHERE endpoint_id = $1 AND status = 'pending'",
    )
    .bind(ep)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(delivery_count, 2);
}

#[sqlx::test(migrations = "../../migrations")]
async fn paused_or_disabled_endpoints_skipped(pool: PgPool) {
    let org = new_org(&pool).await;
    let ep_active = insert_endpoint(&pool, org, "production", "active", &["incident.opened"]).await;
    let _ep_paused = insert_endpoint(&pool, org, "production", "paused", &["incident.opened"]).await;
    let _ep_disabled =
        insert_endpoint(&pool, org, "production", "auto_disabled", &["incident.opened"]).await;

    let mut tx = with_worker(&pool).await.unwrap();
    let event_id = emit_event(
        &mut tx,
        org,
        Env::Production,
        "incident.opened",
        json!({ "incident_id": Uuid::new_v4() }),
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();

    let delivered_endpoints: Vec<Uuid> = sqlx::query_scalar(
        "SELECT endpoint_id FROM webhook_deliveries WHERE event_id = $1",
    )
    .bind(event_id)
    .fetch_all(&pool)
    .await
    .unwrap();

    assert_eq!(delivered_endpoints, vec![ep_active]);
}
