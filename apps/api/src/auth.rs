//! JWT validation and request extractors.
//!
//! `AuthUser` validates the bearer token only. `AuthContext` additionally
//! resolves the organization from the `:org_id` path parameter and the caller's
//! role from `organization_members` — never from token claims.

use std::{collections::HashMap, future::Future, pin::Pin, time::Duration};

use axum::{
    extract::{rejection::PathRejection, FromRequestParts, Path},
    http::{header, request::Parts},
};
use jsonwebtoken::{decode, decode_header, jwk::JwkSet, Algorithm, DecodingKey, Validation};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use sqlx::Row;
use uuid::Uuid;

use crate::{
    db::{with_org, with_worker},
    rbac::Role,
    ApiError, AppState, JwtConfig,
};

pub use crate::config::JwksSource;

/// Only asymmetric algorithms are accepted. `none` and `HS*` are never allowed.
const ALLOWED_ALGS: [Algorithm; 2] = [Algorithm::RS256, Algorithm::ES256];
const LEEWAY_SECS: u64 = 30;

#[derive(Debug, Deserialize)]
struct Claims {
    sub: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActorType {
    User,
    ApiKey,
}

impl ActorType {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::User => "user",
            Self::ApiKey => "api_key",
        }
    }
}

/// Authenticated caller (valid bearer JWT). For routes that are not org-scoped.
#[derive(Debug, Clone, Copy)]
pub struct AuthUser {
    pub user_id: Uuid,
}

/// Authenticated caller within an organization taken from the `:org_id` path
/// parameter. `role` is looked up in `organization_members` (or derived from API key scopes).
#[derive(Debug, Clone, Copy)]
pub struct AuthContext {
    pub user_id: Uuid,
    pub org_id: Uuid,
    pub role: Role,
    pub actor_type: ActorType,
}

/// Fetches the JWKS over HTTPS.
pub struct HttpJwksSource {
    client: reqwest::Client,
    url: String,
}

impl HttpJwksSource {
    pub fn new(url: String) -> Result<Self, String> {
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(10))
            .build()
            .map_err(|e| format!("http client: {e}"))?;
        Ok(Self { client, url })
    }
}

impl JwksSource for HttpJwksSource {
    fn fetch(&self) -> Pin<Box<dyn Future<Output = Result<JwkSet, String>> + Send + '_>> {
        Box::pin(async move {
            let res = self
                .client
                .get(&self.url)
                .send()
                .await
                .map_err(|e| format!("jwks request failed: {e}"))?
                .error_for_status()
                .map_err(|e| format!("jwks request failed: {e}"))?;
            res.json::<JwkSet>()
                .await
                .map_err(|e| format!("jwks response invalid: {e}"))
        })
    }
}

/// Re-fetches the JWKS from `source` and replaces the cached set. On failure the
/// previous set stays in place and the error is returned.
pub async fn refresh_jwks(jwt: &JwtConfig, source: &dyn JwksSource) -> Result<(), String> {
    jwt.load_from(source).await
}

/// Spawns a task that refreshes the JWKS every `interval`, so keys revoked at the
/// IdP stop being trusted without a restart. Failures only log a warning.
pub fn spawn_jwks_refresh(
    jwt: JwtConfig,
    source: std::sync::Arc<dyn JwksSource>,
    interval: Duration,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut ticker = tokio::time::interval_at(tokio::time::Instant::now() + interval, interval);
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            ticker.tick().await;
            match refresh_jwks(&jwt, source.as_ref()).await {
                Ok(()) => tracing::debug!("jwks refreshed"),
                Err(e) => tracing::warn!(error = %e, "periodic jwks refresh failed; keeping previous keys"),
            }
        }
    })
}

impl JwtConfig {
    /// Fetches the JWKS from `source` and stores it. Used at startup.
    pub async fn load_from(&self, source: &dyn JwksSource) -> Result<(), String> {
        let set = source.fetch().await?;
        *self.jwks.write().map_err(|_| "jwks lock poisoned".to_string())? = set;
        Ok(())
    }

    fn cached_key(&self, kid: &str, alg: Algorithm) -> Option<DecodingKey> {
        let set = self.jwks.read().ok()?;
        let jwk = set.find(kid)?;
        // A JWK that declares an algorithm must match the token's.
        if let Some(ka) = jwk.common.key_algorithm {
            if ka.to_string() != format!("{alg:?}") {
                return None;
            }
        }
        DecodingKey::from_jwk(jwk).ok()
    }

    /// Refetches the JWKS, at most once per `min_refetch_interval`.
    /// The attempt is recorded before fetching so failures are rate limited too.
    async fn refetch_if_allowed(&self) {
        let Some(source) = self.source.clone() else { return };
        {
            let Ok(mut last) = self.last_refetch.lock() else { return };
            if let Some(t) = *last {
                if t.elapsed() < self.min_refetch_interval {
                    return;
                }
            }
            *last = Some(std::time::Instant::now());
        }
        match source.fetch().await {
            Ok(set) => {
                if let Ok(mut w) = self.jwks.write() {
                    *w = set;
                }
            }
            Err(e) => tracing::warn!(error = %e, "jwks refetch failed"),
        }
    }

    async fn key_for(&self, kid: &str, alg: Algorithm) -> Option<DecodingKey> {
        if let Some(k) = self.cached_key(kid, alg) {
            return Some(k);
        }
        self.refetch_if_allowed().await;
        self.cached_key(kid, alg)
    }

    /// Validates `token` and returns the `sub` claim as a user id.
    /// Every failure collapses to `Unauthorized`; causes are only logged (never the token).
    pub async fn authenticate(&self, token: &str) -> Result<Uuid, ApiError> {
        let header = decode_header(token).map_err(|_| {
            tracing::debug!("jwt rejected: unparseable header or unsupported alg");
            ApiError::Unauthorized
        })?;
        if !ALLOWED_ALGS.contains(&header.alg) {
            tracing::debug!("jwt rejected: algorithm not allowed");
            return Err(ApiError::Unauthorized);
        }
        let kid = header.kid.as_deref().ok_or_else(|| {
            tracing::debug!("jwt rejected: missing kid");
            ApiError::Unauthorized
        })?;
        let key = self.key_for(kid, header.alg).await.ok_or_else(|| {
            tracing::debug!("jwt rejected: unknown kid");
            ApiError::Unauthorized
        })?;

        let mut v = Validation::new(header.alg);
        v.algorithms = vec![header.alg];
        v.leeway = LEEWAY_SECS;
        v.validate_exp = true;
        v.validate_nbf = true;
        v.set_audience(&[self.audience.as_str()]);
        v.set_required_spec_claims(&["exp", "aud", "sub"]);

        let data = decode::<Claims>(token, &key, &v).map_err(|e| {
            tracing::debug!(kind = ?e.kind(), "jwt rejected");
            ApiError::Unauthorized
        })?;
        Uuid::parse_str(&data.claims.sub).map_err(|_| {
            tracing::debug!("jwt rejected: sub is not a uuid");
            ApiError::Unauthorized
        })
    }
}

fn bearer_token(parts: &Parts) -> Result<&str, ApiError> {
    let value = parts
        .headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .ok_or(ApiError::Unauthorized)?;
    let (scheme, token) = value.split_once(' ').ok_or(ApiError::Unauthorized)?;
    let token = token.trim();
    if !scheme.eq_ignore_ascii_case("bearer") || token.is_empty() {
        return Err(ApiError::Unauthorized);
    }
    Ok(token)
}

impl FromRequestParts<AppState> for AuthUser {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, ApiError> {
        let token = bearer_token(parts)?;
        let user_id = state.jwt.authenticate(token).await?;
        Ok(AuthUser { user_id })
    }
}

async fn extract_org_id(parts: &mut Parts, state: &AppState) -> Result<Uuid, ApiError> {
    let Path(params) = Path::<HashMap<String, String>>::from_request_parts(parts, state)
        .await
        .map_err(|e| match e {
            // Client-supplied path segments that cannot be decoded (e.g. invalid UTF-8
            // after percent-decoding) are a client error.
            PathRejection::FailedToDeserializePathParams(_) => {
                ApiError::BadRequest("invalid path parameter".to_string())
            }
            _ => {
                tracing::error!("AuthContext used on a route without path params");
                ApiError::Internal
            }
        })?;
    let raw = params.get("org_id").ok_or_else(|| {
        tracing::error!("AuthContext used on a route without :org_id");
        ApiError::Internal
    })?;
    Uuid::parse_str(raw).map_err(|_| ApiError::BadRequest("invalid organization id".to_string()))
}

impl FromRequestParts<AppState> for AuthContext {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, ApiError> {
        // Authenticate first so unauthenticated callers learn nothing about routes/params.
        let token = bearer_token(parts)?;

        if token.starts_with("rp_live_") {
            let key_hash = hex::encode(Sha256::digest(token.as_bytes()));
            let lookup_err = |e: sqlx::Error| {
                tracing::error!(error = %e, "api key lookup failed");
                ApiError::Internal
            };
            let mut tx = with_worker(&state.db).await.map_err(lookup_err)?;
            let row = sqlx::query(
                "SELECT id, organization_id, scopes, (revoked_at IS NOT NULL) AS is_revoked \
                 FROM api_keys WHERE key_hash = $1",
            )
            .bind(&key_hash)
            .fetch_optional(&mut *tx)
            .await
            .map_err(lookup_err)?;

            let row = row.ok_or(ApiError::Unauthorized)?;
            let is_revoked: bool = row.get("is_revoked");
            if is_revoked {
                return Err(ApiError::Unauthorized);
            }

            let org_id = extract_org_id(parts, state).await?;
            let key_org_id: Uuid = row.get("organization_id");
            if key_org_id != org_id {
                return Err(ApiError::NotFound);
            }

            let key_id: Uuid = row.get("id");
            let scopes: Vec<String> = row.get("scopes");

            sqlx::query("UPDATE api_keys SET last_used_at = now() WHERE id = $1")
                .bind(key_id)
                .execute(&mut *tx)
                .await
                .map_err(lookup_err)?;
            tx.commit().await.map_err(lookup_err)?;

            let role = if scopes.iter().any(|s| s == "admin") {
                Role::Admin
            } else {
                Role::Developer
            };

            return Ok(AuthContext {
                user_id: key_id,
                org_id,
                role,
                actor_type: ActorType::ApiKey,
            });
        }

        let user_id = state.jwt.authenticate(token).await?;
        let org_id = extract_org_id(parts, state).await?;

        let lookup_err = |e: sqlx::Error| {
            tracing::error!(error = %e, "membership lookup failed");
            ApiError::Internal
        };
        let mut tx = with_org(&state.db, Some(org_id), Some(user_id)).await.map_err(lookup_err)?;
        let role: Option<String> = sqlx::query_scalar(
            "SELECT role FROM organization_members WHERE organization_id = $1 AND user_id = $2",
        )
        .bind(org_id)
        .bind(user_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(lookup_err)?;
        tx.commit().await.map_err(lookup_err)?;

        // Non-member and nonexistent org are indistinguishable: 404, never 403.
        let role = role.ok_or(ApiError::NotFound)?;
        let role: Role = role.parse().map_err(|_| {
            tracing::error!("unknown role value in organization_members");
            ApiError::Internal
        })?;
        Ok(AuthContext {
            user_id,
            org_id,
            role,
            actor_type: ActorType::User,
        })
    }
}

