mod common;

use axum::{
    body::Body,
    http::{header, Method, Request, StatusCode},
};
use common::{add_member, new_org, send, test_app, Resp};
use http_body_util::BodyExt;
use serde_json::{json, Value};
use sqlx::PgPool;
use tower::ServiceExt;
use uuid::Uuid;

async fn send_bearer(
    app: axum::Router,
    method: Method,
    uri: &str,
    token: &str,
    body: Option<Value>,
) -> Resp {
    let mut req = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::AUTHORIZATION, format!("Bearer {token}"));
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
    Resp { status, content_type, body }
}

#[sqlx::test(migrations = "../../migrations")]
async fn create_and_authenticate_with_api_key(pool: PgPool) {
    let org = new_org(&pool).await;
    let admin = Uuid::new_v4();
    add_member(&pool, org, admin, "admin").await;

    let app = || test_app(pool.clone());

    let create = send(
        app(),
        Method::POST,
        &format!("/api/v1/orgs/{org}/api-keys"),
        Some(admin),
        Some(json!({
            "name": "CI Deploy Key",
            "environment": "staging",
            "scopes": ["admin"]
        })),
    )
    .await;
    assert_eq!(create.status, StatusCode::CREATED, "body: {}", create.body);

    let key_id = create.body["id"].as_str().expect("id");
    let plaintext = create.body["key"].as_str().expect("plaintext key");
    let prefix = create.body["key_prefix"].as_str().expect("key_prefix");
    assert!(plaintext.starts_with("rp_live_"), "key: {plaintext}");
    assert_eq!(plaintext.len(), "rp_live_".len() + 32);
    assert_eq!(prefix, &plaintext[..16]);
    assert_eq!(create.body["name"], "CI Deploy Key");
    assert_eq!(create.body["environment"], "staging");
    assert_eq!(create.body["scopes"], json!(["admin"]));
    assert!(create.body.get("key_hash").is_none());
    assert!(create.body["last_used_at"].is_null());
    assert!(create.body["revoked_at"].is_null());

    // Authenticate with the API key against an org-scoped endpoint.
    let list_monitors = send_bearer(
        app(),
        Method::GET,
        &format!("/api/v1/orgs/{org}/monitors"),
        plaintext,
        None,
    )
    .await;
    assert_eq!(list_monitors.status, StatusCode::OK, "body: {}", list_monitors.body);

    // Scoped with "admin", so it can also read audit logs.
    let audit_res = send_bearer(
        app(),
        Method::GET,
        &format!("/api/v1/orgs/{org}/audit-logs"),
        plaintext,
        None,
    )
    .await;
    assert_eq!(audit_res.status, StatusCode::OK, "body: {}", audit_res.body);
    let items = audit_res.body["items"].as_array().unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["action"], "CREATE");
    assert_eq!(items[0]["resource_type"], "api_key");
    assert_eq!(items[0]["resource_id"], key_id);
    // Audit log must never contain plaintext key or key_hash.
    let audit_str = audit_res.body.to_string();
    assert!(!audit_str.contains(plaintext), "plaintext leaked into audit_logs");
    assert!(!audit_str.contains("key_hash"), "key_hash leaked into audit_logs");

    // GET /api-keys shows last_used_at populated and never returns plaintext or key_hash.
    let list_keys = send(
        app(),
        Method::GET,
        &format!("/api/v1/orgs/{org}/api-keys"),
        Some(admin),
        None,
    )
    .await;
    assert_eq!(list_keys.status, StatusCode::OK, "body: {}", list_keys.body);
    let keys = list_keys.body["items"].as_array().unwrap();
    assert_eq!(keys.len(), 1);
    assert_eq!(keys[0]["id"], key_id);
    assert!(keys[0]["last_used_at"].is_string());
    assert!(keys[0].get("key").is_none());
    assert!(keys[0].get("key_hash").is_none());
}

#[sqlx::test(migrations = "../../migrations")]
async fn revoked_api_key_returns_401(pool: PgPool) {
    let org = new_org(&pool).await;
    let admin = Uuid::new_v4();
    add_member(&pool, org, admin, "admin").await;

    let app = || test_app(pool.clone());

    let create = send(
        app(),
        Method::POST,
        &format!("/api/v1/orgs/{org}/api-keys"),
        Some(admin),
        Some(json!({
            "name": "Temp Key",
            "environment": "development"
        })),
    )
    .await;
    assert_eq!(create.status, StatusCode::CREATED);
    let key_id = create.body["id"].as_str().unwrap().to_string();
    let plaintext = create.body["key"].as_str().unwrap().to_string();

    // Works before revocation.
    let ok = send_bearer(
        app(),
        Method::GET,
        &format!("/api/v1/orgs/{org}/monitors"),
        &plaintext,
        None,
    )
    .await;
    assert_eq!(ok.status, StatusCode::OK);

    // Revoke key.
    let revoke = send(
        app(),
        Method::DELETE,
        &format!("/api/v1/orgs/{org}/api-keys/{key_id}"),
        Some(admin),
        None,
    )
    .await;
    assert_eq!(revoke.status, StatusCode::NO_CONTENT);

    // Revoked key -> 401.
    let revoked_res = send_bearer(
        app(),
        Method::GET,
        &format!("/api/v1/orgs/{org}/monitors"),
        &plaintext,
        None,
    )
    .await;
    revoked_res.assert_problem(401);

    // Unknown rp_live_ key -> 401.
    let bogus_res = send_bearer(
        app(),
        Method::GET,
        &format!("/api/v1/orgs/{org}/monitors"),
        "rp_live_00000000000000000000000000000000",
        None,
    )
    .await;
    bogus_res.assert_problem(401);
}

#[sqlx::test(migrations = "../../migrations")]
async fn cross_org_api_key_returns_404(pool: PgPool) {
    let org_a = new_org(&pool).await;
    let org_b = new_org(&pool).await;
    let admin_a = Uuid::new_v4();
    add_member(&pool, org_a, admin_a, "admin").await;

    let app = || test_app(pool.clone());

    let create = send(
        app(),
        Method::POST,
        &format!("/api/v1/orgs/{org_a}/api-keys"),
        Some(admin_a),
        Some(json!({
            "name": "Org A Key",
            "environment": "production",
            "scopes": ["admin"]
        })),
    )
    .await;
    assert_eq!(create.status, StatusCode::CREATED);
    let plaintext = create.body["key"].as_str().unwrap().to_string();

    // Using Org A's key against Org B -> 404 (not 401 or 403).
    let cross = send_bearer(
        app(),
        Method::GET,
        &format!("/api/v1/orgs/{org_b}/monitors"),
        &plaintext,
        None,
    )
    .await;
    cross.assert_problem(404);
}

#[sqlx::test(migrations = "../../migrations")]
async fn developer_can_only_manage_own_dev_staging_keys(pool: PgPool) {
    let org = new_org(&pool).await;
    let admin = Uuid::new_v4();
    let dev = Uuid::new_v4();
    add_member(&pool, org, admin, "admin").await;
    add_member(&pool, org, dev, "developer").await;

    let app = || test_app(pool.clone());

    // Admin creates a staging key.
    let admin_key = send(
        app(),
        Method::POST,
        &format!("/api/v1/orgs/{org}/api-keys"),
        Some(admin),
        Some(json!({
            "name": "Admin Staging",
            "environment": "staging"
        })),
    )
    .await;
    assert_eq!(admin_key.status, StatusCode::CREATED);
    let admin_key_id = admin_key.body["id"].as_str().unwrap().to_string();

    // Developer cannot create a production key -> 403.
    let dev_prod = send(
        app(),
        Method::POST,
        &format!("/api/v1/orgs/{org}/api-keys"),
        Some(dev),
        Some(json!({
            "name": "Dev Prod",
            "environment": "production"
        })),
    )
    .await;
    dev_prod.assert_problem(403);

    // Developer can create development and staging keys -> 201.
    let dev_dev = send(
        app(),
        Method::POST,
        &format!("/api/v1/orgs/{org}/api-keys"),
        Some(dev),
        Some(json!({
            "name": "Dev Local",
            "environment": "development"
        })),
    )
    .await;
    assert_eq!(dev_dev.status, StatusCode::CREATED);
    let dev_key_id = dev_dev.body["id"].as_str().unwrap().to_string();

    let dev_staging = send(
        app(),
        Method::POST,
        &format!("/api/v1/orgs/{org}/api-keys"),
        Some(dev),
        Some(json!({
            "name": "Dev Staging",
            "environment": "staging"
        })),
    )
    .await;
    assert_eq!(dev_staging.status, StatusCode::CREATED);

    // Developer lists keys -> sees only own 2 keys, not admin's key.
    let dev_list = send(
        app(),
        Method::GET,
        &format!("/api/v1/orgs/{org}/api-keys"),
        Some(dev),
        None,
    )
    .await;
    assert_eq!(dev_list.status, StatusCode::OK);
    let items = dev_list.body["items"].as_array().unwrap();
    assert_eq!(items.len(), 2);
    assert!(items.iter().all(|i| i["id"] != admin_key_id));

    // Developer cannot revoke admin's key -> 403.
    let dev_del_admin = send(
        app(),
        Method::DELETE,
        &format!("/api/v1/orgs/{org}/api-keys/{admin_key_id}"),
        Some(dev),
        None,
    )
    .await;
    dev_del_admin.assert_problem(403);

    // Developer can revoke own key -> 204.
    let dev_del_own = send(
        app(),
        Method::DELETE,
        &format!("/api/v1/orgs/{org}/api-keys/{dev_key_id}"),
        Some(dev),
        None,
    )
    .await;
    assert_eq!(dev_del_own.status, StatusCode::NO_CONTENT);
}

#[sqlx::test(migrations = "../../migrations")]
async fn viewer_cannot_manage_api_keys_403(pool: PgPool) {
    let org = new_org(&pool).await;
    let admin = Uuid::new_v4();
    let viewer = Uuid::new_v4();
    add_member(&pool, org, admin, "admin").await;
    add_member(&pool, org, viewer, "viewer").await;

    let app = || test_app(pool.clone());

    let admin_key = send(
        app(),
        Method::POST,
        &format!("/api/v1/orgs/{org}/api-keys"),
        Some(admin),
        Some(json!({
            "name": "Admin Key",
            "environment": "development"
        })),
    )
    .await;
    assert_eq!(admin_key.status, StatusCode::CREATED);
    let key_id = admin_key.body["id"].as_str().unwrap().to_string();

    let post_res = send(
        app(),
        Method::POST,
        &format!("/api/v1/orgs/{org}/api-keys"),
        Some(viewer),
        Some(json!({
            "name": "Viewer Key",
            "environment": "development"
        })),
    )
    .await;
    post_res.assert_problem(403);

    let get_res = send(
        app(),
        Method::GET,
        &format!("/api/v1/orgs/{org}/api-keys"),
        Some(viewer),
        None,
    )
    .await;
    get_res.assert_problem(403);

    let del_res = send(
        app(),
        Method::DELETE,
        &format!("/api/v1/orgs/{org}/api-keys/{key_id}"),
        Some(viewer),
        None,
    )
    .await;
    del_res.assert_problem(403);
}
