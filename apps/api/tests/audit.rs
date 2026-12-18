mod common;

use axum::http::Method;
use common::{add_member, new_org, send, test_app};
use relaypulse_api::db::with_org;
use serde_json::{json, Value};
use sqlx::PgPool;
use uuid::Uuid;

#[sqlx::test(migrations = "../../migrations")]
async fn admin_can_list_audit_logs_viewer_and_developer_403(pool: PgPool) {
    let org = new_org(&pool).await;
    let owner = Uuid::new_v4();
    let admin = Uuid::new_v4();
    let developer = Uuid::new_v4();
    let viewer = Uuid::new_v4();
    add_member(&pool, org, owner, "owner").await;
    add_member(&pool, org, admin, "admin").await;
    add_member(&pool, org, developer, "developer").await;
    add_member(&pool, org, viewer, "viewer").await;

    // Seed one audit entry via monitor creation.
    let res = send(
        test_app(pool.clone()),
        Method::POST,
        &format!("/api/v1/orgs/{org}/monitors"),
        Some(admin),
        Some(json!({
            "environment": "production",
            "name": "API Health",
            "url": "https://example.com/healthz",
            "method": "GET",
            "interval_sec": 60,
            "timeout_ms": 5000
        })),
    )
    .await;
    assert_eq!(res.status.as_u16(), 201, "body: {}", res.body);

    // Unauthenticated -> 401.
    let unauth = send(
        test_app(pool.clone()),
        Method::GET,
        &format!("/api/v1/orgs/{org}/audit-logs"),
        None,
        None,
    )
    .await;
    unauth.assert_problem(401);

    // Viewer and Developer -> 403.
    for role_user in [viewer, developer] {
        let r = send(
            test_app(pool.clone()),
            Method::GET,
            &format!("/api/v1/orgs/{org}/audit-logs"),
            Some(role_user),
            None,
        )
        .await;
        r.assert_problem(403);
    }

    // Admin and Owner -> 200.
    for role_user in [admin, owner] {
        let r = send(
            test_app(pool.clone()),
            Method::GET,
            &format!("/api/v1/orgs/{org}/audit-logs"),
            Some(role_user),
            None,
        )
        .await;
        assert_eq!(r.status.as_u16(), 200, "body: {}", r.body);
        let items = r.body["items"].as_array().expect("items array");
        assert_eq!(items.len(), 1);
        assert_eq!(items[0]["action"], "CREATE");
        assert_eq!(items[0]["resource_type"], "monitor");
        assert!(r.body["next_cursor"].is_null());
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn mutations_record_immutable_audit_entries(pool: PgPool) {
    let org = new_org(&pool).await;
    let owner = Uuid::new_v4();
    let target_member = Uuid::new_v4();
    add_member(&pool, org, owner, "owner").await;
    add_member(&pool, org, target_member, "viewer").await;

    let app = || test_app(pool.clone());

    // 1. Monitor CREATE, UPDATE, DELETE (with secret header that must NEVER leak into audit_logs).
    let secret_header_val = "Bearer super-secret-monitor-token-xyz";
    let m_create = send(
        app(),
        Method::POST,
        &format!("/api/v1/orgs/{org}/monitors"),
        Some(owner),
        Some(json!({
            "environment": "staging",
            "name": "Checkout",
            "url": "https://example.com/checkout",
            "method": "GET",
            "headers": { "Authorization": secret_header_val },
            "interval_sec": 60,
            "timeout_ms": 5000
        })),
    )
    .await;
    assert_eq!(m_create.status.as_u16(), 201, "body: {}", m_create.body);
    let monitor_id = m_create.body["id"].as_str().unwrap().to_string();

    let m_patch = send(
        app(),
        Method::PATCH,
        &format!("/api/v1/orgs/{org}/monitors/{monitor_id}"),
        Some(owner),
        Some(json!({
            "name": "Checkout v2",
            "headers": { "X-Api-Key": "another-secret-value" }
        })),
    )
    .await;
    assert_eq!(m_patch.status.as_u16(), 200, "body: {}", m_patch.body);

    let m_del = send(
        app(),
        Method::DELETE,
        &format!("/api/v1/orgs/{org}/monitors/{monitor_id}"),
        Some(owner),
        None,
    )
    .await;
    assert_eq!(m_del.status.as_u16(), 204);

    // 2. Webhook CREATE, UPDATE, ROTATE_SECRET, DELETE.
    let w_create = send(
        app(),
        Method::POST,
        &format!("/api/v1/orgs/{org}/webhooks"),
        Some(owner),
        Some(json!({
            "environment": "staging",
            "url": "https://example.com/hook",
            "subscribed_events": ["incident.opened"]
        })),
    )
    .await;
    assert_eq!(w_create.status.as_u16(), 201, "body: {}", w_create.body);
    let webhook_id = w_create.body["id"].as_str().unwrap().to_string();
    let webhook_secret_1 = w_create.body["secret"].as_str().unwrap().to_string();

    let w_patch = send(
        app(),
        Method::PATCH,
        &format!("/api/v1/orgs/{org}/webhooks/{webhook_id}"),
        Some(owner),
        Some(json!({ "status": "paused" })),
    )
    .await;
    assert_eq!(w_patch.status.as_u16(), 200, "body: {}", w_patch.body);

    let w_rotate = send(
        app(),
        Method::POST,
        &format!("/api/v1/orgs/{org}/webhooks/{webhook_id}/rotate-secret"),
        Some(owner),
        Some(json!({ "grace_hours": 12 })),
    )
    .await;
    assert_eq!(w_rotate.status.as_u16(), 200, "body: {}", w_rotate.body);
    let webhook_secret_2 = w_rotate.body["secret"].as_str().unwrap().to_string();

    // 3. Delivery REPLAY (requires an existing event + delivery).
    let event_id: Uuid = sqlx::query_scalar(
        "INSERT INTO webhook_events (organization_id, environment, type, payload) \
         VALUES ($1, 'staging', 'incident.opened', '{\"incident_id\":\"1\"}'::jsonb) \
         RETURNING id",
    )
    .bind(org)
    .fetch_one(&pool)
    .await
    .unwrap();

    let delivery_id: Uuid = sqlx::query_scalar(
        "INSERT INTO webhook_deliveries (organization_id, event_id, endpoint_id, status) \
         VALUES ($1, $2, $3, 'dead_letter') \
         RETURNING id",
    )
    .bind(org)
    .bind(event_id)
    .bind(Uuid::parse_str(&webhook_id).unwrap())
    .fetch_one(&pool)
    .await
    .unwrap();

    let d_replay = send(
        app(),
        Method::POST,
        &format!("/api/v1/orgs/{org}/deliveries/{delivery_id}/replay"),
        Some(owner),
        None,
    )
    .await;
    assert_eq!(d_replay.status.as_u16(), 202, "body: {}", d_replay.body);

    // Delete the webhook after replay test.
    let w_del = send(
        app(),
        Method::DELETE,
        &format!("/api/v1/orgs/{org}/webhooks/{webhook_id}"),
        Some(owner),
        None,
    )
    .await;
    assert_eq!(w_del.status.as_u16(), 204);

    // 4. Member ROLE_CHANGE, MEMBER_REMOVE.
    let mem_patch = send(
        app(),
        Method::PATCH,
        &format!("/api/v1/orgs/{org}/members/{target_member}"),
        Some(owner),
        Some(json!({ "role": "developer" })),
    )
    .await;
    assert_eq!(mem_patch.status.as_u16(), 200, "body: {}", mem_patch.body);

    let mem_del = send(
        app(),
        Method::DELETE,
        &format!("/api/v1/orgs/{org}/members/{target_member}"),
        Some(owner),
        None,
    )
    .await;
    assert_eq!(mem_del.status.as_u16(), 204);

    // Query all audit logs.
    let logs = send(
        app(),
        Method::GET,
        &format!("/api/v1/orgs/{org}/audit-logs?limit=100"),
        Some(owner),
        None,
    )
    .await;
    assert_eq!(logs.status.as_u16(), 200, "body: {}", logs.body);
    let items = logs.body["items"].as_array().unwrap();

    // Expect 10 entries:
    // monitor: CREATE, UPDATE, DELETE
    // webhook_endpoint: CREATE, UPDATE, ROTATE_SECRET, DELETE
    // webhook_delivery: REPLAY
    // organization_member: ROLE_CHANGE, MEMBER_REMOVE
    assert_eq!(items.len(), 10, "items: {}", logs.body);

    let pairs: Vec<(&str, &str)> = items
        .iter()
        .map(|it| {
            (
                it["resource_type"].as_str().unwrap(),
                it["action"].as_str().unwrap(),
            )
        })
        .collect();
    for expected in [
        ("monitor", "CREATE"),
        ("monitor", "UPDATE"),
        ("monitor", "DELETE"),
        ("webhook_endpoint", "CREATE"),
        ("webhook_endpoint", "UPDATE"),
        ("webhook_endpoint", "ROTATE_SECRET"),
        ("webhook_endpoint", "DELETE"),
        ("webhook_delivery", "REPLAY"),
        ("organization_member", "ROLE_CHANGE"),
        ("organization_member", "MEMBER_REMOVE"),
    ] {
        assert!(pairs.contains(&expected), "missing {expected:?} in {pairs:?}");
    }

    // Verify filter query params work.
    let filtered = send(
        app(),
        Method::GET,
        &format!("/api/v1/orgs/{org}/audit-logs?resource_type=webhook_endpoint&action=ROTATE_SECRET"),
        Some(owner),
        None,
    )
    .await;
    assert_eq!(filtered.status.as_u16(), 200);
    let f_items = filtered.body["items"].as_array().unwrap();
    assert_eq!(f_items.len(), 1);
    assert_eq!(f_items[0]["resource_id"], webhook_id);
    assert_eq!(f_items[0]["actor_id"], owner.to_string());
    assert_eq!(f_items[0]["actor_type"], "user");

    // Verify no secrets leaked into any audit_logs JSON.
    let serialized = logs.body.to_string();
    for forbidden in [
        secret_header_val,
        "another-secret-value",
        &webhook_secret_1,
        &webhook_secret_2,
        "secret_encrypted",
        "headers_encrypted",
    ] {
        assert!(
            !serialized.contains(forbidden),
            "secret `{forbidden}` leaked into audit_logs: {serialized}"
        );
    }

    // Verify immutability: app role cannot UPDATE or DELETE audit_logs.
    let first_id = items[0]["id"].as_i64().unwrap();
    let mut tx = with_org(&pool, Some(org), Some(owner)).await.unwrap();
    let upd_err = sqlx::query("UPDATE audit_logs SET action = 'TAMPERED' WHERE id = $1")
        .bind(first_id)
        .execute(&mut *tx)
        .await
        .unwrap_err();
    match upd_err {
        sqlx::Error::Database(d) => assert_eq!(d.code().as_deref(), Some("42501")),
        e => panic!("expected 42501 on UPDATE, got {e:?}"),
    }
    tx.rollback().await.unwrap();

    let mut tx = with_org(&pool, Some(org), Some(owner)).await.unwrap();
    let del_err = sqlx::query("DELETE FROM audit_logs WHERE id = $1")
        .bind(first_id)
        .execute(&mut *tx)
        .await
        .unwrap_err();
    match del_err {
        sqlx::Error::Database(d) => assert_eq!(d.code().as_deref(), Some("42501")),
        e => panic!("expected 42501 on DELETE, got {e:?}"),
    }
    tx.rollback().await.unwrap();
}

#[sqlx::test(migrations = "../../migrations")]
async fn cross_org_audit_logs_404(pool: PgPool) {
    let org_a = new_org(&pool).await;
    let org_b = new_org(&pool).await;
    let admin_a = Uuid::new_v4();
    let admin_b = Uuid::new_v4();
    add_member(&pool, org_a, admin_a, "admin").await;
    add_member(&pool, org_b, admin_b, "admin").await;

    // Create a monitor in org_b so org_b has audit logs.
    let res = send(
        test_app(pool.clone()),
        Method::POST,
        &format!("/api/v1/orgs/{org_b}/monitors"),
        Some(admin_b),
        Some(json!({
            "environment": "production",
            "name": "Org B Monitor",
            "url": "https://example.com/b",
            "method": "GET",
            "interval_sec": 60,
            "timeout_ms": 5000
        })),
    )
    .await;
    assert_eq!(res.status.as_u16(), 201);

    // admin_a querying org_b audit logs -> 404.
    let r = send(
        test_app(pool.clone()),
        Method::GET,
        &format!("/api/v1/orgs/{org_b}/audit-logs"),
        Some(admin_a),
        None,
    )
    .await;
    r.assert_problem(404);

    // admin_a querying nonexistent org -> 404.
    let missing_org = Uuid::new_v4();
    let r2 = send(
        test_app(pool.clone()),
        Method::GET,
        &format!("/api/v1/orgs/{missing_org}/audit-logs"),
        Some(admin_a),
        None,
    )
    .await;
    r2.assert_problem(404);
}

#[sqlx::test(migrations = "../../migrations")]
async fn cursor_pagination_audit_logs(pool: PgPool) {
    let org = new_org(&pool).await;
    let admin = Uuid::new_v4();
    add_member(&pool, org, admin, "admin").await;

    for i in 0..5 {
        let res = send(
            test_app(pool.clone()),
            Method::POST,
            &format!("/api/v1/orgs/{org}/monitors"),
            Some(admin),
            Some(json!({
                "environment": "production",
                "name": format!("Monitor {i}"),
                "url": "https://example.com/healthz",
                "method": "GET",
                "interval_sec": 60,
                "timeout_ms": 5000
            })),
        )
        .await;
        assert_eq!(res.status.as_u16(), 201);
    }

    let mut collected_ids: Vec<i64> = Vec::new();
    let mut cursor: Option<String> = None;

    for expected_len in [2usize, 2, 1] {
        let uri = match cursor {
            Some(ref c) => format!("/api/v1/orgs/{org}/audit-logs?limit=2&cursor={c}"),
            None => format!("/api/v1/orgs/{org}/audit-logs?limit=2"),
        };
        let r = send(test_app(pool.clone()), Method::GET, &uri, Some(admin), None).await;
        assert_eq!(r.status.as_u16(), 200, "body: {}", r.body);
        let items = r.body["items"].as_array().unwrap();
        assert_eq!(items.len(), expected_len);
        for item in items {
            collected_ids.push(item["id"].as_i64().unwrap());
        }
        cursor = r.body["next_cursor"].as_str().map(str::to_string);
        if expected_len == 1 {
            assert!(cursor.is_none(), "expected null next_cursor on last page");
        } else {
            assert!(cursor.is_some(), "expected next_cursor");
        }
    }

    assert_eq!(collected_ids.len(), 5);
    // Ordered newest first (id DESC when created_at >=).
    let mut sorted_desc = collected_ids.clone();
    sorted_desc.sort_by(|a, b| b.cmp(a));
    assert_eq!(collected_ids, sorted_desc);

    // Invalid cursor -> 400.
    let bad = send(
        test_app(pool.clone()),
        Method::GET,
        &format!("/api/v1/orgs/{org}/audit-logs?cursor=not-valid-hex"),
        Some(admin),
        None,
    )
    .await;
    bad.assert_problem(400);

    let _: Value = json!(null);
}
