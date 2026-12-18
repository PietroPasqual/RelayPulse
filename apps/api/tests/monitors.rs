mod common;

use std::collections::BTreeMap;

use axum::http::{Method, StatusCode};
use common::*;
use serde_json::{json, Value};
use sqlx::PgPool;
use uuid::Uuid;

fn valid_payload(name: &str, env: &str) -> Value {
    json!({
        "name": name,
        "url": "https://nonexistent.monitor.invalid/health",
        "environment": env,
        "interval_sec": 60
    })
}

async fn create_monitor(pool: &PgPool, org: Uuid, user: Uuid, body: Value) -> Resp {
    send(
        test_app(pool.clone()),
        Method::POST,
        &format!("/api/v1/orgs/{org}/monitors"),
        Some(user),
        Some(body),
    )
    .await
}

async fn seed_monitor(pool: &PgPool, org: Uuid, admin: Uuid, name: &str, env: &str) -> Uuid {
    let r = create_monitor(pool, org, admin, valid_payload(name, env)).await;
    assert_eq!(r.status, StatusCode::CREATED, "seed failed: {}", r.body);
    r.body["id"].as_str().unwrap().parse().unwrap()
}

// --- RBAC ---

#[sqlx::test(migrations = "../../migrations")]
async fn viewer_cannot_write_monitors_403(pool: PgPool) {
    let org = new_org(&pool).await;
    let admin = Uuid::new_v4();
    let viewer = Uuid::new_v4();
    add_member(&pool, org, admin, "admin").await;
    add_member(&pool, org, viewer, "viewer").await;

    let mon_id = seed_monitor(&pool, org, admin, "Staging API", "staging").await;

    let r = create_monitor(&pool, org, viewer, valid_payload("Blocked", "development")).await;
    r.assert_problem(403);

    let r = send(
        test_app(pool.clone()),
        Method::PATCH,
        &format!("/api/v1/orgs/{org}/monitors/{mon_id}"),
        Some(viewer),
        Some(json!({"name": "Hacked"})),
    )
    .await;
    r.assert_problem(403);

    let r = send(
        test_app(pool),
        Method::DELETE,
        &format!("/api/v1/orgs/{org}/monitors/{mon_id}"),
        Some(viewer),
        None,
    )
    .await;
    r.assert_problem(403);
}

#[sqlx::test(migrations = "../../migrations")]
async fn viewer_can_list_and_get(pool: PgPool) {
    let org = new_org(&pool).await;
    let admin = Uuid::new_v4();
    let viewer = Uuid::new_v4();
    add_member(&pool, org, admin, "admin").await;
    add_member(&pool, org, viewer, "viewer").await;

    let mon_id = seed_monitor(&pool, org, admin, "Prod API", "production").await;

    let list = send(
        test_app(pool.clone()),
        Method::GET,
        &format!("/api/v1/orgs/{org}/monitors"),
        Some(viewer),
        None,
    )
    .await;
    assert_eq!(list.status, StatusCode::OK, "{}", list.body);
    let items = list.body["items"].as_array().unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["id"], mon_id.to_string());

    let get = send(
        test_app(pool),
        Method::GET,
        &format!("/api/v1/orgs/{org}/monitors/{mon_id}"),
        Some(viewer),
        None,
    )
    .await;
    assert_eq!(get.status, StatusCode::OK, "{}", get.body);
    assert_eq!(get.body["name"], "Prod API");
}

#[sqlx::test(migrations = "../../migrations")]
async fn developer_creates_in_staging_not_prod(pool: PgPool) {
    let org = new_org(&pool).await;
    let dev = Uuid::new_v4();
    add_member(&pool, org, dev, "developer").await;

    let r_staging = create_monitor(&pool, org, dev, valid_payload("Stg", "staging")).await;
    assert_eq!(r_staging.status, StatusCode::CREATED, "{}", r_staging.body);

    let r_dev = create_monitor(&pool, org, dev, valid_payload("Dev", "development")).await;
    assert_eq!(r_dev.status, StatusCode::CREATED, "{}", r_dev.body);

    let r_prod = create_monitor(&pool, org, dev, valid_payload("Prod", "production")).await;
    r_prod.assert_problem(403);
}

#[sqlx::test(migrations = "../../migrations")]
async fn developer_edits_and_pauses_prod_monitor_200(pool: PgPool) {
    let org = new_org(&pool).await;
    let admin = Uuid::new_v4();
    let dev = Uuid::new_v4();
    add_member(&pool, org, admin, "admin").await;
    add_member(&pool, org, dev, "developer").await;

    let mon_id = seed_monitor(&pool, org, admin, "Prod API", "production").await;

    let r_edit = send(
        test_app(pool.clone()),
        Method::PATCH,
        &format!("/api/v1/orgs/{org}/monitors/{mon_id}"),
        Some(dev),
        Some(json!({"name": "Prod API v2", "status": "paused"})),
    )
    .await;
    assert_eq!(r_edit.status, StatusCode::OK, "{}", r_edit.body);
    assert_eq!(r_edit.body["name"], "Prod API v2");
    assert_eq!(r_edit.body["status"], "paused");

    let r_resume = send(
        test_app(pool),
        Method::PATCH,
        &format!("/api/v1/orgs/{org}/monitors/{mon_id}"),
        Some(dev),
        Some(json!({"status": "active"})),
    )
    .await;
    assert_eq!(r_resume.status, StatusCode::OK, "{}", r_resume.body);
    assert_eq!(r_resume.body["status"], "pending");
}

#[sqlx::test(migrations = "../../migrations")]
async fn developer_cannot_delete_any_monitor_403(pool: PgPool) {
    let org = new_org(&pool).await;
    let admin = Uuid::new_v4();
    let dev = Uuid::new_v4();
    add_member(&pool, org, admin, "admin").await;
    add_member(&pool, org, dev, "developer").await;

    for env in ["development", "staging", "production"] {
        let mon_id = seed_monitor(&pool, org, admin, &format!("Mon {env}"), env).await;
        let r = send(
            test_app(pool.clone()),
            Method::DELETE,
            &format!("/api/v1/orgs/{org}/monitors/{mon_id}"),
            Some(dev),
            None,
        )
        .await;
        r.assert_problem(403);
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn admin_creates_edits_deletes_prod(pool: PgPool) {
    let org = new_org(&pool).await;
    let admin = Uuid::new_v4();
    add_member(&pool, org, admin, "admin").await;

    let created = create_monitor(&pool, org, admin, valid_payload("Prod", "production")).await;
    assert_eq!(created.status, StatusCode::CREATED, "{}", created.body);
    let mon_id: Uuid = created.body["id"].as_str().unwrap().parse().unwrap();

    let patched = send(
        test_app(pool.clone()),
        Method::PATCH,
        &format!("/api/v1/orgs/{org}/monitors/{mon_id}"),
        Some(admin),
        Some(json!({"name": "Prod Updated"})),
    )
    .await;
    assert_eq!(patched.status, StatusCode::OK, "{}", patched.body);
    assert_eq!(patched.body["name"], "Prod Updated");

    let deleted = send(
        test_app(pool.clone()),
        Method::DELETE,
        &format!("/api/v1/orgs/{org}/monitors/{mon_id}"),
        Some(admin),
        None,
    )
    .await;
    assert_eq!(deleted.status, StatusCode::NO_CONTENT);

    let after = send(
        test_app(pool),
        Method::GET,
        &format!("/api/v1/orgs/{org}/monitors/{mon_id}"),
        Some(admin),
        None,
    )
    .await;
    after.assert_problem(404);
}

// --- Isolation ---

#[sqlx::test(migrations = "../../migrations")]
async fn monitor_of_other_org_is_404_via_my_org_path(pool: PgPool) {
    let org_a = new_org(&pool).await;
    let org_b = new_org(&pool).await;
    let user_a = Uuid::new_v4();
    let user_b = Uuid::new_v4();
    add_member(&pool, org_a, user_a, "owner").await;
    add_member(&pool, org_b, user_b, "owner").await;

    let mon_b = seed_monitor(&pool, org_b, user_b, "Org B Mon", "production").await;

    for method in [Method::GET, Method::PATCH, Method::DELETE] {
        let body = if method == Method::PATCH {
            Some(json!({"name": "x"}))
        } else {
            None
        };
        let r = send(
            test_app(pool.clone()),
            method,
            &format!("/api/v1/orgs/{org_a}/monitors/{mon_b}"),
            Some(user_a),
            body,
        )
        .await;
        r.assert_problem(404);
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn list_never_returns_other_org_rows(pool: PgPool) {
    let org_a = new_org(&pool).await;
    let org_b = new_org(&pool).await;
    let user_a = Uuid::new_v4();
    let user_b = Uuid::new_v4();
    add_member(&pool, org_a, user_a, "admin").await;
    add_member(&pool, org_b, user_b, "admin").await;

    let mon_a = seed_monitor(&pool, org_a, user_a, "A1", "staging").await;
    let _mon_b = seed_monitor(&pool, org_b, user_b, "B1", "staging").await;

    let r = send(
        test_app(pool),
        Method::GET,
        &format!("/api/v1/orgs/{org_a}/monitors"),
        Some(user_a),
        None,
    )
    .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    let items = r.body["items"].as_array().unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["id"], mon_a.to_string());
}

// --- SSRF ---

#[sqlx::test(migrations = "../../migrations")]
async fn create_rejects_private_targets(pool: PgPool) {
    let org = new_org(&pool).await;
    let admin = Uuid::new_v4();
    add_member(&pool, org, admin, "admin").await;

    let targets = [
        "http://127.0.0.1/",
        "http://[::1]/",
        "http://localhost/",
        "http://169.254.169.254/latest/meta-data",
        "http://2130706433/",
        "http://[::ffff:127.0.0.1]/",
        "ftp://example.com/",
    ];

    for target in targets {
        let r = create_monitor(
            &pool,
            org,
            admin,
            json!({
                "name": "Bad Target",
                "url": target,
                "environment": "staging",
                "interval_sec": 60
            }),
        )
        .await;
        r.assert_problem(400);
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn patch_url_to_private_target_rejected(pool: PgPool) {
    let org = new_org(&pool).await;
    let admin = Uuid::new_v4();
    add_member(&pool, org, admin, "admin").await;

    let mon_id = seed_monitor(&pool, org, admin, "Valid", "staging").await;

    for target in ["http://127.0.0.1/", "http://localhost/", "http://[::1]/"] {
        let r = send(
            test_app(pool.clone()),
            Method::PATCH,
            &format!("/api/v1/orgs/{org}/monitors/{mon_id}"),
            Some(admin),
            Some(json!({"url": target})),
        )
        .await;
        r.assert_problem(400);
    }

    let get = send(
        test_app(pool),
        Method::GET,
        &format!("/api/v1/orgs/{org}/monitors/{mon_id}"),
        Some(admin),
        None,
    )
    .await;
    assert_eq!(get.status, StatusCode::OK);
    assert_eq!(get.body["url"], "https://nonexistent.monitor.invalid/health");
}

#[sqlx::test(migrations = "../../migrations")]
async fn unresolvable_host_is_accepted(pool: PgPool) {
    let org = new_org(&pool).await;
    let admin = Uuid::new_v4();
    add_member(&pool, org, admin, "admin").await;

    let r = create_monitor(
        &pool,
        org,
        admin,
        json!({
            "name": "NXDOMAIN",
            "url": "http://nonexistent.monitor.invalid/",
            "environment": "staging",
            "interval_sec": 60
        }),
    )
    .await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.body);
}

// --- Secrecy ---

#[sqlx::test(migrations = "../../migrations")]
async fn headers_never_returned_and_stored_encrypted(pool: PgPool) {
    let org = new_org(&pool).await;
    let admin = Uuid::new_v4();
    add_member(&pool, org, admin, "admin").await;

    let secret = "super-secret-token-value-12345";
    let created = create_monitor(
        &pool,
        org,
        admin,
        json!({
            "name": "With Headers",
            "url": "https://nonexistent.monitor.invalid/",
            "environment": "staging",
            "interval_sec": 60,
            "headers": {
                "Authorization": format!("Bearer {secret}"),
                "X-Custom": "custom-val"
            }
        }),
    )
    .await;
    assert_eq!(created.status, StatusCode::CREATED, "{}", created.body);
    let mon_id: Uuid = created.body["id"].as_str().unwrap().parse().unwrap();

    // Neither POST nor GET returns headers or headers_encrypted, nor the secret value.
    assert!(created.body.get("headers").is_none());
    assert!(created.body.get("headers_encrypted").is_none());
    assert!(!created.body.to_string().contains(secret));
    assert_eq!(
        created.body["header_names"],
        json!(["Authorization", "X-Custom"])
    );

    let fetched = send(
        test_app(pool.clone()),
        Method::GET,
        &format!("/api/v1/orgs/{org}/monitors/{mon_id}"),
        Some(admin),
        None,
    )
    .await;
    assert_eq!(fetched.status, StatusCode::OK);
    assert!(fetched.body.get("headers").is_none());
    assert!(fetched.body.get("headers_encrypted").is_none());
    assert!(!fetched.body.to_string().contains(secret));
    assert_eq!(
        fetched.body["header_names"],
        json!(["Authorization", "X-Custom"])
    );

    let blob: Option<Vec<u8>> =
        sqlx::query_scalar("SELECT headers_encrypted FROM monitors WHERE id = $1")
            .bind(mon_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    let blob = blob.expect("headers_encrypted should be populated");
    assert!(
        !blob.windows(secret.len()).any(|w| w == secret.as_bytes()),
        "ciphertext must not contain plaintext secret"
    );

    let decrypted = test_header_cipher().decrypt(&blob).unwrap();
    let mut expected = BTreeMap::new();
    expected.insert("Authorization".to_string(), format!("Bearer {secret}"));
    expected.insert("X-Custom".to_string(), "custom-val".to_string());
    assert_eq!(decrypted, expected);

    // PATCH headers replaces wholesale.
    let patched = send(
        test_app(pool.clone()),
        Method::PATCH,
        &format!("/api/v1/orgs/{org}/monitors/{mon_id}"),
        Some(admin),
        Some(json!({"headers": {"X-Only": "new-val"}})),
    )
    .await;
    assert_eq!(patched.status, StatusCode::OK, "{}", patched.body);
    assert_eq!(patched.body["header_names"], json!(["X-Only"]));

    let blob2: Option<Vec<u8>> =
        sqlx::query_scalar("SELECT headers_encrypted FROM monitors WHERE id = $1")
            .bind(mon_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    let decrypted2 = test_header_cipher().decrypt(&blob2.unwrap()).unwrap();
    let mut expected2 = BTreeMap::new();
    expected2.insert("X-Only".to_string(), "new-val".to_string());
    assert_eq!(decrypted2, expected2);
}

// --- State ---

#[sqlx::test(migrations = "../../migrations")]
async fn environment_is_immutable_400(pool: PgPool) {
    let org = new_org(&pool).await;
    let admin = Uuid::new_v4();
    add_member(&pool, org, admin, "admin").await;

    let mon_id = seed_monitor(&pool, org, admin, "Prod", "production").await;

    let r = send(
        test_app(pool.clone()),
        Method::PATCH,
        &format!("/api/v1/orgs/{org}/monitors/{mon_id}"),
        Some(admin),
        Some(json!({"environment": "development"})),
    )
    .await;
    r.assert_problem(400);

    let env: String = sqlx::query_scalar("SELECT environment FROM monitors WHERE id = $1")
        .bind(mon_id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(env, "production");
}

#[sqlx::test(migrations = "../../migrations")]
async fn resume_resets_counters_and_status(pool: PgPool) {
    let org = new_org(&pool).await;
    let admin = Uuid::new_v4();
    add_member(&pool, org, admin, "admin").await;

    let mon_id = seed_monitor(&pool, org, admin, "Paused Mon", "staging").await;

    sqlx::query(
        "UPDATE monitors \
         SET status = 'paused', consecutive_failures = 3, consecutive_successes = 1, \
             consecutive_degraded = 2, next_check_at = now() + interval '1 day' \
         WHERE id = $1",
    )
    .bind(mon_id)
    .execute(&pool)
    .await
    .unwrap();

    let r = send(
        test_app(pool.clone()),
        Method::PATCH,
        &format!("/api/v1/orgs/{org}/monitors/{mon_id}"),
        Some(admin),
        Some(json!({"status": "active"})),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert_eq!(r.body["status"], "pending");
    assert_eq!(r.body["consecutive_failures"], 0);
    assert_eq!(r.body["consecutive_successes"], 0);
    assert_eq!(r.body["consecutive_degraded"], 0);

    let due_soon: bool = sqlx::query_scalar(
        "SELECT next_check_at <= now() + interval '5 seconds' FROM monitors WHERE id = $1",
    )
    .bind(mon_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(due_soon, "next_check_at should be reset to now()");

    // Resuming a non-paused monitor is a no-op on status/counters.
    sqlx::query(
        "UPDATE monitors SET status = 'down', consecutive_failures = 5 WHERE id = $1",
    )
    .bind(mon_id)
    .execute(&pool)
    .await
    .unwrap();

    let r2 = send(
        test_app(pool),
        Method::PATCH,
        &format!("/api/v1/orgs/{org}/monitors/{mon_id}"),
        Some(admin),
        Some(json!({"status": "active"})),
    )
    .await;
    assert_eq!(r2.status, StatusCode::OK, "{}", r2.body);
    assert_eq!(r2.body["status"], "down");
    assert_eq!(r2.body["consecutive_failures"], 5);
}

#[sqlx::test(migrations = "../../migrations")]
async fn pause_then_list_filter_by_status(pool: PgPool) {
    let org = new_org(&pool).await;
    let admin = Uuid::new_v4();
    add_member(&pool, org, admin, "admin").await;

    let m1 = seed_monitor(&pool, org, admin, "M1", "staging").await;
    let m2 = seed_monitor(&pool, org, admin, "M2", "production").await;

    let p = send(
        test_app(pool.clone()),
        Method::PATCH,
        &format!("/api/v1/orgs/{org}/monitors/{m1}"),
        Some(admin),
        Some(json!({"status": "paused"})),
    )
    .await;
    assert_eq!(p.status, StatusCode::OK);
    assert_eq!(p.body["status"], "paused");

    let paused_list = send(
        test_app(pool.clone()),
        Method::GET,
        &format!("/api/v1/orgs/{org}/monitors?status=paused"),
        Some(admin),
        None,
    )
    .await;
    assert_eq!(paused_list.status, StatusCode::OK);
    let items = paused_list.body["items"].as_array().unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["id"], m1.to_string());

    let pending_list = send(
        test_app(pool.clone()),
        Method::GET,
        &format!("/api/v1/orgs/{org}/monitors?status=pending"),
        Some(admin),
        None,
    )
    .await;
    assert_eq!(pending_list.status, StatusCode::OK);
    let items = pending_list.body["items"].as_array().unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["id"], m2.to_string());

    let stg_list = send(
        test_app(pool),
        Method::GET,
        &format!("/api/v1/orgs/{org}/monitors?environment=staging"),
        Some(admin),
        None,
    )
    .await;
    assert_eq!(stg_list.status, StatusCode::OK);
    let items = stg_list.body["items"].as_array().unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["id"], m1.to_string());
}

// --- Hygiene ---

#[sqlx::test(migrations = "../../migrations")]
async fn cursor_pagination_over_5_monitors_limit_2(pool: PgPool) {
    let org = new_org(&pool).await;
    let admin = Uuid::new_v4();
    add_member(&pool, org, admin, "admin").await;

    let mut created = vec![];
    for i in 0..5 {
        let id = seed_monitor(&pool, org, admin, &format!("Mon {i}"), "staging").await;
        created.push(id.to_string());
    }

    let mut seen = vec![];
    let mut cursor: Option<String> = None;
    let mut pages = 0;
    loop {
        let uri = match &cursor {
            Some(c) => format!("/api/v1/orgs/{org}/monitors?limit=2&cursor={c}"),
            None => format!("/api/v1/orgs/{org}/monitors?limit=2"),
        };
        let r = send(test_app(pool.clone()), Method::GET, &uri, Some(admin), None).await;
        assert_eq!(r.status, StatusCode::OK, "{}", r.body);
        let items = r.body["items"].as_array().unwrap();
        assert!(items.len() <= 2);
        for it in items {
            seen.push(it["id"].as_str().unwrap().to_string());
        }
        pages += 1;
        match r.body["next_cursor"].as_str() {
            Some(c) => cursor = Some(c.to_string()),
            None => {
                assert!(r.body["next_cursor"].is_null());
                break;
            }
        }
        assert!(pages < 10);
    }
    assert_eq!(pages, 3);
    assert_eq!(seen.len(), 5);
    let mut a = seen.clone();
    a.sort();
    a.dedup();
    assert_eq!(a.len(), 5);
    let mut b = created.clone();
    b.sort();
    assert_eq!(a, b);
}

#[sqlx::test(migrations = "../../migrations")]
async fn malformed_monitor_uuid_400(pool: PgPool) {
    let org = new_org(&pool).await;
    let admin = Uuid::new_v4();
    add_member(&pool, org, admin, "admin").await;

    for method in [Method::GET, Method::PATCH, Method::DELETE] {
        let body = if method == Method::PATCH {
            Some(json!({"name": "x"}))
        } else {
            None
        };
        let r = send(
            test_app(pool.clone()),
            method,
            &format!("/api/v1/orgs/{org}/monitors/not-a-uuid"),
            Some(admin),
            body,
        )
        .await;
        r.assert_problem(400);
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn unknown_monitor_404(pool: PgPool) {
    let org = new_org(&pool).await;
    let admin = Uuid::new_v4();
    add_member(&pool, org, admin, "admin").await;
    let missing = Uuid::new_v4();

    for method in [Method::GET, Method::PATCH, Method::DELETE] {
        let body = if method == Method::PATCH {
            Some(json!({"name": "x"}))
        } else {
            None
        };
        let r = send(
            test_app(pool.clone()),
            method,
            &format!("/api/v1/orgs/{org}/monitors/{missing}"),
            Some(admin),
            body,
        )
        .await;
        r.assert_problem(404);
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn validation_errors_are_problem_json_400(pool: PgPool) {
    let org = new_org(&pool).await;
    let admin = Uuid::new_v4();
    add_member(&pool, org, admin, "admin").await;

    let bad_creates = [
        json!({"name": "", "url": "https://nonexistent.monitor.invalid/", "environment": "staging", "interval_sec": 60}),
        json!({"name": "Bad Interval", "url": "https://nonexistent.monitor.invalid/", "environment": "staging", "interval_sec": 45}),
        json!({"name": "Body on GET", "url": "https://nonexistent.monitor.invalid/", "environment": "staging", "interval_sec": 60, "method": "GET", "body": "{}"}),
        json!({"name": "Big Timeout", "url": "https://nonexistent.monitor.invalid/", "environment": "staging", "interval_sec": 60, "timeout_ms": 20000}),
        json!({"name": "Degraded > Timeout", "url": "https://nonexistent.monitor.invalid/", "environment": "staging", "interval_sec": 60, "timeout_ms": 2000, "degraded_ms": 5000}),
        json!({"name": "Bad Status Range", "url": "https://nonexistent.monitor.invalid/", "environment": "staging", "interval_sec": 60, "expected_status_min": 400, "expected_status_max": 200}),
        json!({"name": "Value No Pointer", "url": "https://nonexistent.monitor.invalid/", "environment": "staging", "interval_sec": 60, "expect_json_value": "ok"}),
        json!({"name": "Forbidden Header", "url": "https://nonexistent.monitor.invalid/", "environment": "staging", "interval_sec": 60, "headers": {"Host": "evil.com"}}),
    ];

    for payload in bad_creates {
        let r = create_monitor(&pool, org, admin, payload).await;
        r.assert_problem(400);
    }

    // Merged invariants on PATCH against stored monitor.
    let mon_id = seed_monitor(&pool, org, admin, "Base", "staging").await;
    let bad_patches = [
        json!({"body": "{}"}),
        json!({"expected_status_min": 500}),
        json!({"degraded_ms": 12000}),
        json!({"expect_json_value": "ok"}),
    ];
    for payload in bad_patches {
        let r = send(
            test_app(pool.clone()),
            Method::PATCH,
            &format!("/api/v1/orgs/{org}/monitors/{mon_id}"),
            Some(admin),
            Some(payload),
        )
        .await;
        r.assert_problem(400);
    }
}
