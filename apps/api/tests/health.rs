use std::sync::Arc;

use axum::{body::Body, http::{header, Request, StatusCode}};
use http_body_util::BodyExt;
use relaypulse_api::{app, app_with_cors, AppState, HeaderCipher, JwtConfig, SsrfPolicy, SystemResolver};
use sqlx::postgres::PgPoolOptions;
use tower::ServiceExt;

fn state() -> AppState {
    let db = PgPoolOptions::new()
        .connect_lazy("postgres://relaypulse@localhost:5433/relaypulse")
        .expect("lazy pool");
    let header_cipher = Arc::new(
        HeaderCipher::from_base64("QkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkI=").unwrap(),
    );
    AppState {
        db,
        jwt: JwtConfig::new("relaypulse".to_string()),
        header_cipher,
        ssrf: SsrfPolicy::strict(),
        resolver: Arc::new(SystemResolver),
    }
}

#[tokio::test]
async fn health_returns_ok() {
    let res = app(state())
        .oneshot(Request::get("/healthz").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let body = res.into_body().collect().await.unwrap().to_bytes();
    assert_eq!(&body[..], b"ok");
}

#[tokio::test]
async fn unknown_route_is_problem_json() {
    let res = app(state())
        .oneshot(Request::get("/nope").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::NOT_FOUND);
    assert_eq!(res.headers()[header::CONTENT_TYPE], "application/problem+json");
    let body = res.into_body().collect().await.unwrap().to_bytes();
    let v: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(v["status"], 404);
    assert!(v["type"].is_string() && v["title"].is_string() && v["detail"].is_string());
}

#[tokio::test]
async fn cors_preflight_allows_configured_origin() {
    let res = app(state())
        .oneshot(
            Request::builder()
                .method("OPTIONS")
                .uri("/healthz")
                .header(header::ORIGIN, "http://localhost:5173")
                .header(header::ACCESS_CONTROL_REQUEST_METHOD, "GET")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert!(
        res.status() == StatusCode::OK || res.status() == StatusCode::NO_CONTENT,
        "expected 200 or 204, got {}",
        res.status()
    );
    assert!(
        res.headers().contains_key(header::ACCESS_CONTROL_ALLOW_ORIGIN),
        "missing access-control-allow-origin header"
    );

    let configured = app_with_cors(
        state(),
        Some("http://localhost:5173, https://app.example.com"),
    );
    let allowed = configured
        .clone()
        .oneshot(
            Request::builder()
                .method("OPTIONS")
                .uri("/healthz")
                .header(header::ORIGIN, "http://localhost:5173")
                .header(header::ACCESS_CONTROL_REQUEST_METHOD, "POST")
                .header(
                    header::ACCESS_CONTROL_REQUEST_HEADERS,
                    "authorization,content-type,idempotency-key,x-chaos-key",
                )
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert!(
        allowed.status() == StatusCode::OK || allowed.status() == StatusCode::NO_CONTENT,
        "expected 200 or 204, got {}",
        allowed.status()
    );
    assert_eq!(
        allowed.headers()[header::ACCESS_CONTROL_ALLOW_ORIGIN],
        "http://localhost:5173"
    );

    let disallowed = configured
        .oneshot(
            Request::builder()
                .method("OPTIONS")
                .uri("/healthz")
                .header(header::ORIGIN, "https://evil.example.com")
                .header(header::ACCESS_CONTROL_REQUEST_METHOD, "GET")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert!(!disallowed
        .headers()
        .contains_key(header::ACCESS_CONTROL_ALLOW_ORIGIN));
}
