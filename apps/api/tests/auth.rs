use std::{
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
};

use axum::{
    body::Body,
    http::{header, Request, StatusCode},
    routing::get,
    Json, Router,
};
use http_body_util::BodyExt;
use jsonwebtoken::{jwk::JwkSet, Algorithm, EncodingKey, Header};
use relaypulse_api::{
    auth::{AuthContext, AuthUser, JwksSource},
    AppState, JwtConfig, SsrfPolicy, SystemResolver,
};
use serde_json::{json, Value};
use sqlx::PgPool;
use tower::ServiceExt;
use uuid::Uuid;

mod common;
use common::*;

fn b64(v: &Value) -> String {
    use base64_url::encode;
    encode(v.to_string().as_bytes())
}

mod base64_url {
    // tiny base64url (no padding) encoder for hand-crafted tokens
    pub fn encode(input: &[u8]) -> String {
        const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
        let mut out = String::new();
        for chunk in input.chunks(3) {
            let b = [chunk[0], *chunk.get(1).unwrap_or(&0), *chunk.get(2).unwrap_or(&0)];
            let n = ((b[0] as u32) << 16) | ((b[1] as u32) << 8) | b[2] as u32;
            out.push(T[(n >> 18) as usize & 63] as char);
            out.push(T[(n >> 12) as usize & 63] as char);
            if chunk.len() > 1 {
                out.push(T[(n >> 6) as usize & 63] as char);
            }
            if chunk.len() > 2 {
                out.push(T[n as usize & 63] as char);
            }
        }
        out
    }
}

struct CountingSource {
    calls: AtomicUsize,
    set: JwkSet,
}

impl JwksSource for CountingSource {
    fn fetch(
        &self,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<JwkSet, String>> + Send + '_>> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let set = self.set.clone();
        Box::pin(async move { Ok(set) })
    }
}

async fn whoami(ctx: AuthContext) -> Json<Value> {
    Json(json!({"user_id": ctx.user_id.to_string(), "org_id": ctx.org_id.to_string(), "role": ctx.role.to_string()}))
}

async fn me(user: AuthUser) -> Json<Value> {
    Json(json!({"user_id": user.user_id.to_string()}))
}

fn router(pool: PgPool, jwt: JwtConfig) -> Router {
    Router::new()
        .route("/orgs/{org_id}/whoami", get(whoami))
        .route("/me", get(me))
        .with_state(AppState {
            db: pool,
            jwt,
            header_cipher: common::test_header_cipher(),
            ssrf: SsrfPolicy::strict(),
            resolver: Arc::new(SystemResolver),
        })
}

fn default_router(pool: PgPool) -> Router {
    router(pool, JwtConfig::with_jwks(AUD.to_string(), jwks(JWKS)))
}

async fn call(app: Router, uri: &str, token: Option<&str>) -> (StatusCode, Option<String>, Value) {
    let mut req = Request::get(uri);
    if let Some(t) = token {
        req = req.header(header::AUTHORIZATION, format!("Bearer {t}"));
    }
    let res = app.oneshot(req.body(Body::empty()).unwrap()).await.unwrap();
    let status = res.status();
    let ct = res
        .headers()
        .get(header::CONTENT_TYPE)
        .map(|v| v.to_str().unwrap().to_string());
    let body = res.into_body().collect().await.unwrap().to_bytes();
    let v = serde_json::from_slice(&body).unwrap_or(Value::Null);
    (status, ct, v)
}

fn assert_401(r: &(StatusCode, Option<String>, Value)) {
    assert_eq!(r.0, StatusCode::UNAUTHORIZED);
    assert_eq!(r.1.as_deref(), Some("application/problem+json"));
    assert_eq!(r.2["status"], 401);
}

#[sqlx::test(migrations = "../../migrations")]
async fn valid_token_member_ok(pool: PgPool) {
    let org = new_org(&pool).await;
    let user = Uuid::new_v4();
    add_member(&pool, org, user, "admin").await;
    let (st, _, body) = call(
        default_router(pool),
        &format!("/orgs/{org}/whoami"),
        Some(&good_token(user)),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(body["user_id"], user.to_string());
    assert_eq!(body["org_id"], org.to_string());
    assert_eq!(body["role"], "admin");
}

#[sqlx::test(migrations = "../../migrations")]
async fn es256_token_ok(pool: PgPool) {
    let user = Uuid::new_v4();
    let t = sign_with(
        Algorithm::ES256,
        Some("test-ec"),
        EC_PEM,
        &claims(&user.to_string(), AUD, now() + 600),
    );
    let (st, _, body) = call(default_router(pool), "/me", Some(&t)).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(body["user_id"], user.to_string());
}

#[sqlx::test(migrations = "../../migrations")]
async fn role_comes_from_db_not_token_claims(pool: PgPool) {
    let org = new_org(&pool).await;
    let user = Uuid::new_v4();
    add_member(&pool, org, user, "viewer").await;
    let c = json!({"sub": user.to_string(), "aud": AUD, "exp": now() + 600,
                   "role": "owner", "org_id": Uuid::new_v4().to_string()});
    let t = sign_with(Algorithm::RS256, Some("test-rsa"), RSA_PEM, &c);
    let (st, _, body) = call(default_router(pool), &format!("/orgs/{org}/whoami"), Some(&t)).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(body["role"], "viewer");
    assert_eq!(body["org_id"], org.to_string());
}

#[sqlx::test(migrations = "../../migrations")]
async fn missing_header_401(pool: PgPool) {
    let r = call(default_router(pool), "/me", None).await;
    assert_401(&r);
}

#[sqlx::test(migrations = "../../migrations")]
async fn non_bearer_scheme_401(pool: PgPool) {
    let t = good_token(Uuid::new_v4());
    let req = Request::get("/me")
        .header(header::AUTHORIZATION, format!("Basic {t}"))
        .body(Body::empty())
        .unwrap();
    let res = default_router(pool).oneshot(req).await.unwrap();
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);
}

#[sqlx::test(migrations = "../../migrations")]
async fn expired_token_401(pool: PgPool) {
    let t = sign_with(
        Algorithm::RS256,
        Some("test-rsa"),
        RSA_PEM,
        &claims(&Uuid::new_v4().to_string(), AUD, now() - 3600),
    );
    assert_401(&call(default_router(pool), "/me", Some(&t)).await);
}

#[sqlx::test(migrations = "../../migrations")]
async fn missing_exp_401(pool: PgPool) {
    let t = sign_with(
        Algorithm::RS256,
        Some("test-rsa"),
        RSA_PEM,
        &json!({"sub": Uuid::new_v4().to_string(), "aud": AUD}),
    );
    assert_401(&call(default_router(pool), "/me", Some(&t)).await);
}

#[sqlx::test(migrations = "../../migrations")]
async fn wrong_audience_401(pool: PgPool) {
    let t = sign_with(
        Algorithm::RS256,
        Some("test-rsa"),
        RSA_PEM,
        &claims(&Uuid::new_v4().to_string(), "someone-else", now() + 600),
    );
    assert_401(&call(default_router(pool), "/me", Some(&t)).await);
}

#[sqlx::test(migrations = "../../migrations")]
async fn missing_audience_401(pool: PgPool) {
    let t = sign_with(
        Algorithm::RS256,
        Some("test-rsa"),
        RSA_PEM,
        &json!({"sub": Uuid::new_v4().to_string(), "exp": now() + 600}),
    );
    assert_401(&call(default_router(pool), "/me", Some(&t)).await);
}

#[sqlx::test(migrations = "../../migrations")]
async fn alg_none_401(pool: PgPool) {
    let header = b64(&json!({"alg": "none", "typ": "JWT", "kid": "test-rsa"}));
    let payload = b64(&claims(&Uuid::new_v4().to_string(), AUD, now() + 600));
    for t in [format!("{header}.{payload}."), format!("{header}.{payload}")] {
        assert_401(&call(default_router(pool.clone()), "/me", Some(&t)).await);
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn hs256_signed_with_public_material_401(pool: PgPool) {
    // Algorithm-confusion attempt: HS256 using the JWK modulus as the secret.
    let jwk: Value = serde_json::from_str(JWKS).unwrap();
    let n = jwk["keys"][0]["n"].as_str().unwrap();
    let mut h = Header::new(Algorithm::HS256);
    h.kid = Some("test-rsa".into());
    let t = jsonwebtoken::encode(
        &h,
        &claims(&Uuid::new_v4().to_string(), AUD, now() + 600),
        &EncodingKey::from_secret(n.as_bytes()),
    )
    .unwrap();
    assert_401(&call(default_router(pool), "/me", Some(&t)).await);
}

#[sqlx::test(migrations = "../../migrations")]
async fn bad_signature_401_and_body_is_generic(pool: PgPool) {
    let sub = Uuid::new_v4().to_string();
    let forged = sign_with(Algorithm::RS256, Some("test-rsa"), OTHER_RSA_PEM, &claims(&sub, AUD, now() + 600));
    let expired = sign_with(Algorithm::RS256, Some("test-rsa"), RSA_PEM, &claims(&sub, AUD, now() - 3600));
    let a = call(default_router(pool.clone()), "/me", Some(&forged)).await;
    let b = call(default_router(pool), "/me", Some(&expired)).await;
    assert_401(&a);
    assert_401(&b);
    assert_eq!(a.2, b.2, "401 body must not distinguish failure causes");
}

#[sqlx::test(migrations = "../../migrations")]
async fn invalid_sub_401(pool: PgPool) {
    let t = sign_with(
        Algorithm::RS256,
        Some("test-rsa"),
        RSA_PEM,
        &claims("not-a-uuid", AUD, now() + 600),
    );
    assert_401(&call(default_router(pool), "/me", Some(&t)).await);
}

#[sqlx::test(migrations = "../../migrations")]
async fn missing_kid_401(pool: PgPool) {
    let t = sign_with(
        Algorithm::RS256,
        None,
        RSA_PEM,
        &claims(&Uuid::new_v4().to_string(), AUD, now() + 600),
    );
    assert_401(&call(default_router(pool), "/me", Some(&t)).await);
}

#[sqlx::test(migrations = "../../migrations")]
async fn non_member_gets_404(pool: PgPool) {
    let org = new_org(&pool).await;
    add_member(&pool, org, Uuid::new_v4(), "owner").await;
    let outsider = Uuid::new_v4();
    // outsider belongs to a different org
    let other = new_org(&pool).await;
    add_member(&pool, other, outsider, "owner").await;
    let (st, ct, body) = call(
        default_router(pool),
        &format!("/orgs/{org}/whoami"),
        Some(&good_token(outsider)),
    )
    .await;
    assert_eq!(st, StatusCode::NOT_FOUND);
    assert_eq!(ct.as_deref(), Some("application/problem+json"));
    assert_eq!(body["status"], 404);
}

#[sqlx::test(migrations = "../../migrations")]
async fn user_in_no_org_gets_404_not_500(pool: PgPool) {
    let org = new_org(&pool).await;
    let (st, _, _) = call(
        default_router(pool),
        &format!("/orgs/{org}/whoami"),
        Some(&good_token(Uuid::new_v4())),
    )
    .await;
    assert_eq!(st, StatusCode::NOT_FOUND);
}

#[sqlx::test(migrations = "../../migrations")]
async fn nonexistent_org_looks_like_non_member(pool: PgPool) {
    let (st, _, _) = call(
        default_router(pool),
        &format!("/orgs/{}/whoami", Uuid::new_v4()),
        Some(&good_token(Uuid::new_v4())),
    )
    .await;
    assert_eq!(st, StatusCode::NOT_FOUND);
}

#[sqlx::test(migrations = "../../migrations")]
async fn malformed_org_uuid_400(pool: PgPool) {
    let (st, ct, body) = call(
        default_router(pool),
        "/orgs/not-a-uuid/whoami",
        Some(&good_token(Uuid::new_v4())),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    assert_eq!(ct.as_deref(), Some("application/problem+json"));
    assert_eq!(body["status"], 400);
}

#[sqlx::test(migrations = "../../migrations")]
async fn invalid_utf8_org_segment_400(pool: PgPool) {
    let (st, ct, body) = call(
        default_router(pool),
        "/orgs/%FF/whoami",
        Some(&good_token(Uuid::new_v4())),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    assert_eq!(ct.as_deref(), Some("application/problem+json"));
    assert_eq!(body["status"], 400);
}

#[sqlx::test(migrations = "../../migrations")]
async fn unauthenticated_beats_malformed_uuid(pool: PgPool) {
    let (st, _, _) = call(default_router(pool), "/orgs/not-a-uuid/whoami", None).await;
    assert_eq!(st, StatusCode::UNAUTHORIZED);
}

#[sqlx::test(migrations = "../../migrations")]
async fn unknown_kid_refetches_jwks_and_accepts_rotated_key(pool: PgPool) {
    let src = Arc::new(CountingSource { calls: AtomicUsize::new(0), set: jwks(JWKS) });
    let jwt = JwtConfig::with_jwks(AUD.to_string(), jwks(JWKS_OTHER_RSA)).with_source(src.clone());
    // Cached set holds "test-rsa" as the OTHER key; token uses "test-ec" which is unknown locally.
    let user = Uuid::new_v4();
    let t = sign_with(
        Algorithm::ES256,
        Some("test-ec"),
        EC_PEM,
        &claims(&user.to_string(), AUD, now() + 600),
    );
    let (st, _, _) = call(router(pool, jwt), "/me", Some(&t)).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(src.calls.load(Ordering::SeqCst), 1);
}

#[sqlx::test(migrations = "../../migrations")]
async fn unknown_kid_refetch_is_rate_limited_to_once_per_minute(pool: PgPool) {
    let src = Arc::new(CountingSource { calls: AtomicUsize::new(0), set: jwks(JWKS) });
    let jwt = JwtConfig::with_jwks(AUD.to_string(), jwks(JWKS)).with_source(src.clone());
    let t = sign_with(
        Algorithm::RS256,
        Some("ghost"),
        RSA_PEM,
        &claims(&Uuid::new_v4().to_string(), AUD, now() + 600),
    );
    let app = router(pool, jwt);
    for _ in 0..5 {
        assert_401(&call(app.clone(), "/me", Some(&t)).await);
    }
    assert_eq!(src.calls.load(Ordering::SeqCst), 1, "refetch must be rate limited");
}

fn token_with_nbf(user: Uuid, nbf: u64) -> String {
    let mut c = claims(&user.to_string(), AUD, now() + 600);
    c["nbf"] = json!(nbf);
    sign_with(Algorithm::RS256, Some("test-rsa"), RSA_PEM, &c)
}

#[sqlx::test(migrations = "../../migrations")]
async fn nbf_in_the_future_401(pool: PgPool) {
    let t = token_with_nbf(Uuid::new_v4(), now() + 3600);
    assert_401(&call(default_router(pool), "/me", Some(&t)).await);
}

#[sqlx::test(migrations = "../../migrations")]
async fn nbf_slightly_in_the_past_ok(pool: PgPool) {
    let t = token_with_nbf(Uuid::new_v4(), now() - 5);
    let (st, _, _) = call(default_router(pool), "/me", Some(&t)).await;
    assert_eq!(st, StatusCode::OK);
}

/// Source whose current set can be swapped or made to fail.
struct SwitchSource {
    set: std::sync::Mutex<Option<JwkSet>>,
}

impl JwksSource for SwitchSource {
    fn fetch(
        &self,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<JwkSet, String>> + Send + '_>> {
        let r = self.set.lock().unwrap().clone().ok_or_else(|| "idp down".to_string());
        Box::pin(async move { r })
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn refresh_drops_revoked_key(pool: PgPool) {
    let jwt = JwtConfig::with_jwks(AUD.to_string(), jwks(JWKS));
    let user = Uuid::new_v4();
    let app = router(pool, jwt.clone());
    let (st, _, _) = call(app.clone(), "/me", Some(&good_token(user))).await;
    assert_eq!(st, StatusCode::OK);

    // The IdP revoked "test-rsa" (its JWKS now only holds a different key).
    let src = SwitchSource { set: std::sync::Mutex::new(Some(jwks(JWKS_OTHER_RSA))) };
    relaypulse_api::auth::refresh_jwks(&jwt, &src).await.unwrap();
    // No source is wired for on-demand refetch, so a 401 proves the cache changed.
    assert_401(&call(app, "/me", Some(&good_token(user))).await);
}

#[sqlx::test(migrations = "../../migrations")]
async fn failed_refresh_keeps_old_set(pool: PgPool) {
    let jwt = JwtConfig::with_jwks(AUD.to_string(), jwks(JWKS));
    let src = SwitchSource { set: std::sync::Mutex::new(None) };
    assert!(relaypulse_api::auth::refresh_jwks(&jwt, &src).await.is_err());
    let (st, _, _) = call(router(pool, jwt), "/me", Some(&good_token(Uuid::new_v4()))).await;
    assert_eq!(st, StatusCode::OK);
}
