use std::{
    future::Future,
    net::SocketAddr,
    pin::Pin,
    sync::{Arc, Mutex, RwLock},
    time::{Duration, Instant},
};

use jsonwebtoken::jwk::JwkSet;

use crate::crypto::HeaderCipher;

const DEFAULT_JWKS_REFRESH_SECS: u64 = 600;
const MIN_JWKS_REFRESH_SECS: u64 = 60;

#[derive(Debug, Clone)]
pub struct Config {
    pub database_url: String,
    pub jwt_jwks_url: String,
    pub jwt_audience: String,
    pub bind_addr: SocketAddr,
    /// Background JWKS refresh interval (`JWKS_REFRESH_SECS`, default 600, minimum 60).
    pub jwks_refresh: Duration,
    /// AES-256-GCM key for encrypting monitor custom headers (`MONITOR_HEADERS_KEY`).
    pub monitor_headers_key: HeaderCipher,
    /// Whether SSRF guard permits private/loopback targets (`ALLOW_PRIVATE_TARGETS`, default false).
    pub allow_private_targets: bool,
}

impl Config {
    /// Reads `DATABASE_URL`, `JWT_JWKS_URL`, `JWT_AUDIENCE`, `MONITOR_HEADERS_KEY`, `BIND_ADDR` and optional `JWKS_REFRESH_SECS`, `ALLOW_PRIVATE_TARGETS`.
    pub fn from_env() -> Result<Self, String> {
        fn var(name: &str) -> Result<String, String> {
            std::env::var(name).map_err(|_| format!("missing env var {name}"))
        }
        let bind = std::env::var("BIND_ADDR").unwrap_or_else(|_| "0.0.0.0:8080".to_string());
        let refresh = match std::env::var("JWKS_REFRESH_SECS") {
            Ok(v) => v
                .trim()
                .parse::<u64>()
                .map_err(|e| format!("invalid JWKS_REFRESH_SECS {v:?}: {e}"))?,
            Err(_) => DEFAULT_JWKS_REFRESH_SECS,
        };
        let raw_key = var("MONITOR_HEADERS_KEY")?;
        let monitor_headers_key = HeaderCipher::from_base64(&raw_key)
            .map_err(|e| format!("invalid MONITOR_HEADERS_KEY: {e}"))?;
        let allow_private_targets = match std::env::var("ALLOW_PRIVATE_TARGETS") {
            Ok(v) => matches!(v.trim().to_ascii_lowercase().as_str(), "true" | "1"),
            Err(_) => false,
        };
        Ok(Self {
            jwks_refresh: Duration::from_secs(refresh.max(MIN_JWKS_REFRESH_SECS)),
            database_url: var("DATABASE_URL")?,
            jwt_jwks_url: var("JWT_JWKS_URL")?,
            jwt_audience: var("JWT_AUDIENCE")?,
            bind_addr: bind
                .parse()
                .map_err(|e| format!("invalid BIND_ADDR {bind:?}: {e}"))?,
            monitor_headers_key,
            allow_private_targets,
        })
    }
}

/// Source of the JWKS used to (re)load signing keys; injectable for tests.
pub trait JwksSource: Send + Sync {
    fn fetch(&self) -> Pin<Box<dyn Future<Output = Result<JwkSet, String>> + Send + '_>>;
}

/// JWT validation settings and key cache.
#[derive(Clone)]
pub struct JwtConfig {
    pub audience: String,
    pub jwks: Arc<RwLock<JwkSet>>,
    pub(crate) source: Option<Arc<dyn JwksSource>>,
    pub(crate) min_refetch_interval: Duration,
    /// When the last on-demand refetch was attempted (success or failure).
    pub(crate) last_refetch: Arc<Mutex<Option<Instant>>>,
}

impl JwtConfig {
    pub fn new(audience: String) -> Self {
        Self::with_jwks(audience, JwkSet { keys: vec![] })
    }

    pub fn with_jwks(audience: String, jwks: JwkSet) -> Self {
        Self {
            audience,
            jwks: Arc::new(RwLock::new(jwks)),
            source: None,
            min_refetch_interval: Duration::from_secs(60),
            last_refetch: Arc::new(Mutex::new(None)),
        }
    }

    /// Enables refetching the JWKS from `source` when a token carries an unknown `kid`.
    pub fn with_source(mut self, source: Arc<dyn JwksSource>) -> Self {
        self.source = Some(source);
        self
    }
}
