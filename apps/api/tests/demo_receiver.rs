mod common;

use std::time::{Duration, Instant};

use axum::{
    body::Body,
    http::{header, Method, Request, StatusCode},
};
use common::*;
use http_body_util::BodyExt;
use relaypulse_api::webhook_crypto::build_signature_header;
use serde_json::{json, Value};
use sqlx::PgPool;
use tower::ServiceExt;
use uuid::Uuid;

async fn send_demo(
    app: axum::Router,
    method: Method,
    uri: &str,
    headers: Vec<(&str, String)>,
    body: Option<String>,
) -> Resp {
    let mut req = Request::builder().method(method).uri(uri);
    for (k, v) in headers {
        req = req.header(k, v);
    }
    let body = match body {
        Some(b) => {
            req = req.header(header::CONTENT_TYPE, "application/json");
            Body::from(b)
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

#[sqlx::test(migrations = "../../migrations")]
async fn healthy_returns_200_and_validates_hmac(pool: PgPool) {
    let app = test_app(pool);

    // Without secret: returns 200 with signature_valid: null
    let r = send_demo(
        app.clone(),
        Method::GET,
        "/api/demo/receiver/healthy",
        vec![],
        None,
    )
    .await;
    assert_eq!(r.status, StatusCode::OK, "body: {}", r.body);
    assert_eq!(r.body["mode"], "healthy");
    assert_eq!(r.body["signature_valid"], Value::Null);

    // With secret + valid HMAC: returns 200 with signature_valid: true
    let secret = "whsec_demo_test_secret";
    let payload = json!({ "event": "webhook.test" }).to_string();
    let ts = now() as i64;
    let sig = build_signature_header(ts, secret, None, payload.as_bytes());

    let r = send_demo(
        app.clone(),
        Method::POST,
        &format!("/api/demo/receiver/healthy?secret={secret}"),
        vec![("X-RelayPulse-Signature", sig)],
        Some(payload.clone()),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK, "body: {}", r.body);
    assert_eq!(r.body["mode"], "healthy");
    assert_eq!(r.body["signature_valid"], true);

    // With secret + invalid HMAC: returns 401
    let r = send_demo(
        app.clone(),
        Method::POST,
        &format!("/api/demo/receiver/healthy?secret={secret}"),
        vec![("X-RelayPulse-Signature", format!("t={ts},v1=deadbeef"))],
        Some(payload.clone()),
    )
    .await;
    assert_eq!(r.status, StatusCode::UNAUTHORIZED, "body: {}", r.body);

    // With secret + missing HMAC header: returns 401
    let r = send_demo(
        app,
        Method::POST,
        &format!("/api/demo/receiver/healthy?secret={secret}"),
        vec![],
        Some(payload),
    )
    .await;
    assert_eq!(r.status, StatusCode::UNAUTHORIZED, "body: {}", r.body);
}

#[sqlx::test(migrations = "../../migrations")]
async fn flaky_fails_twice_then_succeeds(pool: PgPool) {
    let app = test_app(pool);
    let delivery_id = Uuid::new_v4().to_string();

    // Attempt 1 -> 503
    let r1 = send_demo(
        app.clone(),
        Method::POST,
        "/api/demo/receiver/flaky",
        vec![("X-RelayPulse-Delivery-Id", delivery_id.clone())],
        Some("{}".to_string()),
    )
    .await;
    assert_eq!(r1.status, StatusCode::SERVICE_UNAVAILABLE, "body: {}", r1.body);

    // Attempt 2 -> 503
    let r2 = send_demo(
        app.clone(),
        Method::POST,
        "/api/demo/receiver/flaky",
        vec![("X-RelayPulse-Delivery-Id", delivery_id.clone())],
        Some("{}".to_string()),
    )
    .await;
    assert_eq!(r2.status, StatusCode::SERVICE_UNAVAILABLE, "body: {}", r2.body);

    // Attempt 3 -> 200
    let r3 = send_demo(
        app.clone(),
        Method::POST,
        "/api/demo/receiver/flaky",
        vec![("X-RelayPulse-Delivery-Id", delivery_id)],
        Some("{}".to_string()),
    )
    .await;
    assert_eq!(r3.status, StatusCode::OK, "body: {}", r3.body);
    assert_eq!(r3.body["mode"], "flaky");
    assert_eq!(r3.body["attempt"], 3);

    // Also supports X-Chaos-Key
    let chaos_key = Uuid::new_v4().to_string();
    for expected_status in [
        StatusCode::SERVICE_UNAVAILABLE,
        StatusCode::SERVICE_UNAVAILABLE,
        StatusCode::OK,
    ] {
        let r = send_demo(
            app.clone(),
            Method::GET,
            "/api/demo/receiver/flaky",
            vec![("X-Chaos-Key", chaos_key.clone())],
            None,
        )
        .await;
        assert_eq!(r.status, expected_status, "body: {}", r.body);
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn slow_delays_over_2s(pool: PgPool) {
    let app = test_app(pool);
    let start = Instant::now();
    let r = send_demo(
        app,
        Method::GET,
        "/api/demo/receiver/slow",
        vec![],
        None,
    )
    .await;
    let elapsed = start.elapsed();

    assert_eq!(r.status, StatusCode::OK, "body: {}", r.body);
    assert_eq!(r.body["mode"], "slow");
    assert!(
        elapsed >= Duration::from_millis(2000),
        "expected >= 2000ms delay, got {:?}",
        elapsed
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn down_returns_500(pool: PgPool) {
    let app = test_app(pool);

    let r_get = send_demo(
        app.clone(),
        Method::GET,
        "/api/demo/receiver/down",
        vec![],
        None,
    )
    .await;
    assert_eq!(r_get.status, StatusCode::INTERNAL_SERVER_ERROR, "body: {}", r_get.body);
    assert_eq!(r_get.body["mode"], "down");

    let r_post = send_demo(
        app,
        Method::POST,
        "/api/demo/receiver/down",
        vec![],
        Some("{}".to_string()),
    )
    .await;
    assert_eq!(r_post.status, StatusCode::INTERNAL_SERVER_ERROR, "body: {}", r_post.body);
    assert_eq!(r_post.body["mode"], "down");
}

#[sqlx::test(migrations = "../../migrations")]
async fn unknown_mode_returns_404(pool: PgPool) {
    let app = test_app(pool);

    let r = send_demo(
        app.clone(),
        Method::GET,
        "/api/demo/receiver/unknown-mode",
        vec![],
        None,
    )
    .await;
    r.assert_problem(404);

    let r_post = send_demo(
        app,
        Method::POST,
        "/api/demo/receiver/unknown-mode",
        vec![],
        Some("{}".to_string()),
    )
    .await;
    r_post.assert_problem(404);
}
