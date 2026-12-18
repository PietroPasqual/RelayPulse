#![allow(dead_code)]
//! Shared integration-test helpers (token signing, fixed JWKS, request helpers).

use std::{
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};

use axum::{
    body::Body,
    http::{header, Method, Request, StatusCode},
    Router,
};
use http_body_util::BodyExt;
use jsonwebtoken::{jwk::JwkSet, Algorithm, EncodingKey, Header};
use relaypulse_api::{app, AppState, HeaderCipher, JwtConfig, SsrfPolicy, SystemResolver};
use serde_json::{json, Value};
use sqlx::PgPool;
use tower::ServiceExt;
use uuid::Uuid;

pub const AUD: &str = "relaypulse";
/// Fixed 32-byte key (0x42 repeated) encoded as base64 for tests.
pub const TEST_HEADERS_KEY: &str = "QkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkI=";
pub const RSA_PEM: &[u8] = include_bytes!("../fixtures/test_rsa.pem");
pub const OTHER_RSA_PEM: &[u8] = include_bytes!("../fixtures/other_rsa.pem");
pub const EC_PEM: &[u8] = include_bytes!("../fixtures/test_ec_pkcs8.pem");
pub const JWKS: &str = include_str!("../fixtures/jwks.json");
pub const JWKS_OTHER_RSA: &str = include_str!("../fixtures/jwks_other_rsa.json");

pub fn test_header_cipher() -> Arc<HeaderCipher> {
    Arc::new(HeaderCipher::from_base64(TEST_HEADERS_KEY).expect("valid test key"))
}

pub fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs()
}

pub fn jwks(s: &str) -> JwkSet {
    serde_json::from_str(s).unwrap()
}

pub fn claims(sub: &str, aud: &str, exp: u64) -> Value {
    json!({ "sub": sub, "aud": aud, "exp": exp })
}

pub fn sign_with(alg: Algorithm, kid: Option<&str>, pem: &[u8], claims: &Value) -> String {
    let key = match alg {
        Algorithm::ES256 => EncodingKey::from_ec_pem(pem).unwrap(),
        _ => EncodingKey::from_rsa_pem(pem).unwrap(),
    };
    let mut h = Header::new(alg);
    h.kid = kid.map(str::to_string);
    jsonwebtoken::encode(&h, claims, &key).unwrap()
}

pub fn good_token(sub: Uuid) -> String {
    sign_with(
        Algorithm::RS256,
        Some("test-rsa"),
        RSA_PEM,
        &claims(&sub.to_string(), AUD, now() + 600),
    )
}

/// The real application router with the fixed test JWKS.
pub fn test_app(pool: PgPool) -> Router {
    app(AppState {
        db: pool,
        jwt: JwtConfig::with_jwks(AUD.to_string(), jwks(JWKS)),
        header_cipher: test_header_cipher(),
        ssrf: SsrfPolicy::strict(),
        resolver: Arc::new(SystemResolver),
    })
}

pub struct Resp {
    pub status: StatusCode,
    pub content_type: Option<String>,
    pub body: Value,
}

impl Resp {
    pub fn assert_problem(&self, status: u16) {
        assert_eq!(self.status.as_u16(), status, "body: {}", self.body);
        assert_eq!(self.content_type.as_deref(), Some("application/problem+json"));
        assert_eq!(self.body["status"], status);
    }
}

/// Sends a request with a raw body (for malformed-JSON tests).
pub async fn send_raw(
    app: Router,
    method: Method,
    uri: &str,
    user: Option<Uuid>,
    raw_body: Option<String>,
) -> Resp {
    let mut req = Request::builder().method(method).uri(uri);
    if let Some(u) = user {
        req = req.header(header::AUTHORIZATION, format!("Bearer {}", good_token(u)));
    }
    let body = match raw_body {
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
    Resp { status, content_type, body }
}

pub async fn send(
    app: Router,
    method: Method,
    uri: &str,
    user: Option<Uuid>,
    body: Option<Value>,
) -> Resp {
    send_raw(app, method, uri, user, body.map(|b| b.to_string())).await
}

pub async fn new_org(pool: &PgPool) -> Uuid {
    let slug = Uuid::new_v4().to_string();
    sqlx::query_scalar("INSERT INTO organizations (name, slug) VALUES ($1, $1) RETURNING id")
        .bind(slug)
        .fetch_one(pool)
        .await
        .unwrap()
}

pub async fn add_member(pool: &PgPool, org: Uuid, user: Uuid, role: &str) {
    sqlx::query("INSERT INTO organization_members (organization_id, user_id, role) VALUES ($1, $2, $3)")
        .bind(org)
        .bind(user)
        .bind(role)
        .execute(pool)
        .await
        .unwrap();
}
