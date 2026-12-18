mod common;

use axum::http::{Method, StatusCode};
use common::*;
use serde_json::{json, Value};
use sqlx::{PgPool, Row};
use uuid::Uuid;

fn valid_webhook(env: &str) -> Value {
    json!({
        "environment": env,
        "url": "https://nonexistent.webhook.invalid/hook",
        "subscribed_events": ["incident.opened", "incident.resolved"]
    })
}

async fn create_webhook(pool: &PgPool, org: Uuid, user: Uuid, body: Value) -> Resp {
    send(
        test_app(pool.clone()),
        Method::POST,
        &format!("/api/v1/orgs/{org}/webhooks"),
        Some(user),
        Some(body),
    )
    .await
}

async fn seed_webhook(pool: &PgPool, org: Uuid, user: Uuid, env: &str) -> (Uuid, String) {
    let r = create_webhook(pool, org, user, valid_webhook(env)).await;
    assert_eq!(r.status, StatusCode::CREATED, "seed failed: {}", r.body);
    let id = r.body["id"].as_str().unwrap().parse().unwrap();
    let secret = r.body["secret"].as_str().unwrap().to_string();
    (id, secret)
}

#[sqlx::test(migrations = "../../migrations")]
async fn developer_creates_lists_patches_deletes_webhook(pool: PgPool) {
    let org = new_org(&pool).await;
    let dev = Uuid::new_v4();
    add_member(&pool, org, dev, "developer").await;

    // Create
    let created = create_webhook(&pool, org, dev, valid_webhook("production")).await;
    assert_eq!(created.status, StatusCode::CREATED, "{}", created.body);
    assert_eq!(created.body["organization_id"], org.to_string());
    assert_eq!(created.body["environment"], "production");
    assert_eq!(created.body["url"], "https://nonexistent.webhook.invalid/hook");
    assert_eq!(
        created.body["subscribed_events"],
        json!(["incident.opened", "incident.resolved"])
    );
    assert_eq!(created.body["status"], "active");
    let secret = created.body["secret"].as_str().expect("secret on create");
    assert!(secret.starts_with("whsec_"), "secret={secret}");
    assert!(created.body.get("secret_encrypted").is_none());
    assert!(created.body.get("previous_secret_encrypted").is_none());

    let id: Uuid = created.body["id"].as_str().unwrap().parse().unwrap();

    // List (never exposes secret or encrypted blobs)
    let list = send(
        test_app(pool.clone()),
        Method::GET,
        &format!("/api/v1/orgs/{org}/webhooks"),
        Some(dev),
        None,
    )
    .await;
    assert_eq!(list.status, StatusCode::OK, "{}", list.body);
    let items = list.body["items"].as_array().unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["id"], id.to_string());
    assert!(items[0].get("secret").is_none());
    assert!(items[0].get("secret_encrypted").is_none());
    assert!(items[0].get("previous_secret_encrypted").is_none());

    // Patch url, subscribed_events, status -> paused
    let patched = send(
        test_app(pool.clone()),
        Method::PATCH,
        &format!("/api/v1/orgs/{org}/webhooks/{id}"),
        Some(dev),
        Some(json!({
            "url": "https://updated.webhook.invalid/v2",
            "subscribed_events": ["monitor.degraded", "cert.expiring"],
            "status": "paused"
        })),
    )
    .await;
    assert_eq!(patched.status, StatusCode::OK, "{}", patched.body);
    assert_eq!(patched.body["url"], "https://updated.webhook.invalid/v2");
    assert_eq!(
        patched.body["subscribed_events"],
        json!(["monitor.degraded", "cert.expiring"])
    );
    assert_eq!(patched.body["status"], "paused");

    // Reject auto_disabled as patch input and unknown fields
    let bad_status = send(
        test_app(pool.clone()),
        Method::PATCH,
        &format!("/api/v1/orgs/{org}/webhooks/{id}"),
        Some(dev),
        Some(json!({ "status": "auto_disabled" })),
    )
    .await;
    bad_status.assert_problem(400);

    let unknown_field = send(
        test_app(pool.clone()),
        Method::PATCH,
        &format!("/api/v1/orgs/{org}/webhooks/{id}"),
        Some(dev),
        Some(json!({ "unknown": true })),
    )
    .await;
    unknown_field.assert_problem(400);

    // Re-enabling an auto_disabled endpoint resets consecutive_dlq_count = 0
    sqlx::query(
        "UPDATE webhook_endpoints SET status = 'auto_disabled', consecutive_dlq_count = 25 WHERE id = $1",
    )
    .bind(id)
    .execute(&pool)
    .await
    .unwrap();

    let reenabled = send(
        test_app(pool.clone()),
        Method::PATCH,
        &format!("/api/v1/orgs/{org}/webhooks/{id}"),
        Some(dev),
        Some(json!({ "status": "active" })),
    )
    .await;
    assert_eq!(reenabled.status, StatusCode::OK, "{}", reenabled.body);
    assert_eq!(reenabled.body["status"], "active");
    assert_eq!(reenabled.body["consecutive_dlq_count"], 0);

    // Delete
    let deleted = send(
        test_app(pool.clone()),
        Method::DELETE,
        &format!("/api/v1/orgs/{org}/webhooks/{id}"),
        Some(dev),
        None,
    )
    .await;
    assert_eq!(deleted.status, StatusCode::NO_CONTENT);

    let after_del = send(
        test_app(pool),
        Method::GET,
        &format!("/api/v1/orgs/{org}/webhooks"),
        Some(dev),
        None,
    )
    .await;
    assert_eq!(after_del.status, StatusCode::OK);
    assert_eq!(after_del.body["items"].as_array().unwrap().len(), 0);
}

#[sqlx::test(migrations = "../../migrations")]
async fn viewer_cannot_write_webhook_403(pool: PgPool) {
    let org = new_org(&pool).await;
    let dev = Uuid::new_v4();
    let viewer = Uuid::new_v4();
    add_member(&pool, org, dev, "developer").await;
    add_member(&pool, org, viewer, "viewer").await;

    let (id, _) = seed_webhook(&pool, org, dev, "staging").await;

    // Viewer can list
    let list = send(
        test_app(pool.clone()),
        Method::GET,
        &format!("/api/v1/orgs/{org}/webhooks"),
        Some(viewer),
        None,
    )
    .await;
    assert_eq!(list.status, StatusCode::OK, "{}", list.body);
    assert_eq!(list.body["items"].as_array().unwrap().len(), 1);

    // Viewer cannot create, patch, delete, rotate-secret, or trigger test
    create_webhook(&pool, org, viewer, valid_webhook("development"))
        .await
        .assert_problem(403);

    send(
        test_app(pool.clone()),
        Method::PATCH,
        &format!("/api/v1/orgs/{org}/webhooks/{id}"),
        Some(viewer),
        Some(json!({ "status": "paused" })),
    )
    .await
    .assert_problem(403);

    send(
        test_app(pool.clone()),
        Method::DELETE,
        &format!("/api/v1/orgs/{org}/webhooks/{id}"),
        Some(viewer),
        None,
    )
    .await
    .assert_problem(403);

    send(
        test_app(pool.clone()),
        Method::POST,
        &format!("/api/v1/orgs/{org}/webhooks/{id}/rotate-secret"),
        Some(viewer),
        None,
    )
    .await
    .assert_problem(403);

    send(
        test_app(pool),
        Method::POST,
        &format!("/api/v1/orgs/{org}/webhooks/{id}/test"),
        Some(viewer),
        None,
    )
    .await
    .assert_problem(403);
}

#[sqlx::test(migrations = "../../migrations")]
async fn developer_cannot_rotate_secret_403(pool: PgPool) {
    let org = new_org(&pool).await;
    let dev = Uuid::new_v4();
    add_member(&pool, org, dev, "developer").await;

    let (id, _) = seed_webhook(&pool, org, dev, "production").await;

    send(
        test_app(pool),
        Method::POST,
        &format!("/api/v1/orgs/{org}/webhooks/{id}/rotate-secret"),
        Some(dev),
        None,
    )
    .await
    .assert_problem(403);
}

#[sqlx::test(migrations = "../../migrations")]
async fn admin_rotates_secret_with_grace_period(pool: PgPool) {
    let org = new_org(&pool).await;
    let admin = Uuid::new_v4();
    add_member(&pool, org, admin, "admin").await;

    let (id, secret1) = seed_webhook(&pool, org, admin, "production").await;

    // Default 24h grace period (empty body)
    let rot1 = send(
        test_app(pool.clone()),
        Method::POST,
        &format!("/api/v1/orgs/{org}/webhooks/{id}/rotate-secret"),
        Some(admin),
        None,
    )
    .await;
    assert_eq!(rot1.status, StatusCode::OK, "{}", rot1.body);
    let secret2 = rot1.body["secret"].as_str().unwrap().to_string();
    assert!(secret2.starts_with("whsec_"));
    assert_ne!(secret2, secret1);
    assert!(rot1.body["secret_grace_until"].as_str().is_some());

    let cipher = test_header_cipher();
    let row = sqlx::query(
        "SELECT secret_encrypted, previous_secret_encrypted, \
                extract(epoch FROM (secret_grace_until - now()))::bigint AS grace_secs \
         FROM webhook_endpoints WHERE id = $1",
    )
    .bind(id)
    .fetch_one(&pool)
    .await
    .unwrap();

    let enc_cur: Vec<u8> = row.get("secret_encrypted");
    let enc_prev: Vec<u8> = row.get("previous_secret_encrypted");
    let grace_secs: i64 = row.get("grace_secs");
    assert_eq!(cipher.decrypt_secret(&enc_cur).unwrap(), secret2);
    assert_eq!(cipher.decrypt_secret(&enc_prev).unwrap(), secret1);
    assert!(
        (86300..=86410).contains(&grace_secs),
        "expected ~24h grace, got {grace_secs}s"
    );

    // Custom grace_hours
    let rot2 = send(
        test_app(pool.clone()),
        Method::POST,
        &format!("/api/v1/orgs/{org}/webhooks/{id}/rotate-secret"),
        Some(admin),
        Some(json!({ "grace_hours": 48 })),
    )
    .await;
    assert_eq!(rot2.status, StatusCode::OK, "{}", rot2.body);
    let secret3 = rot2.body["secret"].as_str().unwrap().to_string();
    assert_ne!(secret3, secret2);

    // Out-of-range grace_hours rejected with 400
    send(
        test_app(pool.clone()),
        Method::POST,
        &format!("/api/v1/orgs/{org}/webhooks/{id}/rotate-secret"),
        Some(admin),
        Some(json!({ "grace_hours": 0 })),
    )
    .await
    .assert_problem(400);

    send(
        test_app(pool),
        Method::POST,
        &format!("/api/v1/orgs/{org}/webhooks/{id}/rotate-secret"),
        Some(admin),
        Some(json!({ "grace_hours": 169 })),
    )
    .await
    .assert_problem(400);
}

#[sqlx::test(migrations = "../../migrations")]
async fn create_rejects_ssrf_url_400(pool: PgPool) {
    let org = new_org(&pool).await;
    let dev = Uuid::new_v4();
    add_member(&pool, org, dev, "developer").await;

    for bad_url in [
        "http://127.0.0.1/hook",
        "http://169.254.169.254/latest/meta-data",
        "http://10.0.0.1/internal",
        "ftp://example.com/hook",
        "not-a-url",
    ] {
        let r = create_webhook(
            &pool,
            org,
            dev,
            json!({
                "environment": "staging",
                "url": bad_url,
                "subscribed_events": ["incident.opened"]
            }),
        )
        .await;
        r.assert_problem(400);
    }

    // Also reject unknown event names and empty subscribed_events
    create_webhook(
        &pool,
        org,
        dev,
        json!({
            "environment": "staging",
            "url": "https://nonexistent.webhook.invalid/hook",
            "subscribed_events": ["unknown.event"]
        }),
    )
    .await
    .assert_problem(400);

    create_webhook(
        &pool,
        org,
        dev,
        json!({
            "environment": "staging",
            "url": "https://nonexistent.webhook.invalid/hook",
            "subscribed_events": []
        }),
    )
    .await
    .assert_problem(400);
}

#[sqlx::test(migrations = "../../migrations")]
async fn test_endpoint_enqueues_delivery(pool: PgPool) {
    let org = new_org(&pool).await;
    let dev = Uuid::new_v4();
    add_member(&pool, org, dev, "developer").await;

    let (id, _) = seed_webhook(&pool, org, dev, "staging").await;

    let r = send(
        test_app(pool.clone()),
        Method::POST,
        &format!("/api/v1/orgs/{org}/webhooks/{id}/test"),
        Some(dev),
        None,
    )
    .await;
    assert_eq!(r.status, StatusCode::ACCEPTED, "{}", r.body);
    let event_id: Uuid = r.body["event_id"].as_str().unwrap().parse().unwrap();
    let delivery_id: Uuid = r.body["delivery_id"].as_str().unwrap().parse().unwrap();

    let ev = sqlx::query(
        "SELECT organization_id, environment, type FROM webhook_events WHERE id = $1",
    )
    .bind(event_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(ev.get::<Uuid, _>("organization_id"), org);
    assert_eq!(ev.get::<String, _>("environment"), "staging");
    assert_eq!(ev.get::<String, _>("type"), "webhook.test");

    let del = sqlx::query(
        "SELECT organization_id, event_id, endpoint_id, status \
         FROM webhook_deliveries WHERE id = $1",
    )
    .bind(delivery_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(del.get::<Uuid, _>("organization_id"), org);
    assert_eq!(del.get::<Uuid, _>("event_id"), event_id);
    assert_eq!(del.get::<Uuid, _>("endpoint_id"), id);
    assert_eq!(del.get::<String, _>("status"), "pending");
}

#[sqlx::test(migrations = "../../migrations")]
async fn cross_org_webhook_is_404(pool: PgPool) {
    let org_a = new_org(&pool).await;
    let org_b = new_org(&pool).await;
    let admin_a = Uuid::new_v4();
    let admin_b = Uuid::new_v4();
    add_member(&pool, org_a, admin_a, "admin").await;
    add_member(&pool, org_b, admin_b, "admin").await;

    let (id_a, _) = seed_webhook(&pool, org_a, admin_a, "production").await;

    send(
        test_app(pool.clone()),
        Method::PATCH,
        &format!("/api/v1/orgs/{org_b}/webhooks/{id_a}"),
        Some(admin_b),
        Some(json!({ "status": "paused" })),
    )
    .await
    .assert_problem(404);

    send(
        test_app(pool.clone()),
        Method::DELETE,
        &format!("/api/v1/orgs/{org_b}/webhooks/{id_a}"),
        Some(admin_b),
        None,
    )
    .await
    .assert_problem(404);

    send(
        test_app(pool.clone()),
        Method::POST,
        &format!("/api/v1/orgs/{org_b}/webhooks/{id_a}/rotate-secret"),
        Some(admin_b),
        None,
    )
    .await
    .assert_problem(404);

    send(
        test_app(pool),
        Method::POST,
        &format!("/api/v1/orgs/{org_b}/webhooks/{id_a}/test"),
        Some(admin_b),
        None,
    )
    .await
    .assert_problem(404);
}
