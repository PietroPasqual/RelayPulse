use std::sync::Arc;

use axum::{body::Body, http::{header, Request, StatusCode}};
use http_body_util::BodyExt;
use relaypulse_api::{app, AppState, HeaderCipher, JwtConfig, SsrfPolicy, SystemResolver};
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
