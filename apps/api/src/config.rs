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
const DEFAULT_SCHEDULER_TICK_SECS: u64 = 10;
const DEFAULT_CHECK_CONCURRENCY: usize = 50;
const DEFAULT_WEBHOOK_TICK_SECS: u64 = 5;
const DEFAULT_WEBHOOK_CONCURRENCY: usize = 20;
const DEFAULT_ROLLUP_INTERVAL_SECS: u64 = 3600;
const DEFAULT_DB_MAX_CONNECTIONS: u32 = 15;

#[derive(Debug, Clone)]
pub struct Config {
    pub database_url: String,
    /// Maximum Postgres pool connections (`DB_MAX_CONNECTIONS`, default 15).
    pub db_max_connections: u32,
    pub jwt_jwks_url: String,
    pub jwt_audience: String,
    pub bind_addr: SocketAddr,
    /// Background JWKS refresh interval (`JWKS_REFRESH_SECS`, default 600, minimum 60).
    pub jwks_refresh: Duration,
    /// AES-256-GCM key for encrypting monitor custom headers (`MONITOR_HEADERS_KEY`).
    pub monitor_headers_key: HeaderCipher,
    /// Whether SSRF guard permits private/loopback targets (`ALLOW_PRIVATE_TARGETS`, default false).
    pub allow_private_targets: bool,
    /// Whether the background check scheduler runs in-process (`SCHEDULER_ENABLED`, default true).
    pub scheduler_enabled: bool,
    /// Scheduler tick interval in seconds (`SCHEDULER_TICK_SECS`, default 10).
    pub scheduler_tick_secs: u64,
    /// Maximum concurrent in-flight monitor checks (`CHECK_CONCURRENCY`, default 50).
    pub check_concurrency: usize,
    /// Webhook worker tick interval in seconds (`WEBHOOK_TICK_SECS`, default 5).
    pub webhook_tick_secs: u64,
    /// Maximum concurrent in-flight webhook deliveries (`WEBHOOK_CONCURRENCY`, default 20).
    pub webhook_concurrency: usize,
    /// Daily rollup and check retention purge interval in seconds (`ROLLUP_INTERVAL_SECS`, default 3600, minimum 1).
    pub rollup_interval_secs: u64,
    /// Optional allowed CORS origin(s) (`CORS_ORIGIN`, comma-separated; unset = permissive `*`).
    pub cors_origin: Option<String>,
    /// Whether to run embedded SQL migrations at startup before self_check (`AUTO_MIGRATE`, default false).
    pub auto_migrate: bool,
}

impl Config {
    /// Reads `DATABASE_URL`, `JWT_JWKS_URL`, `JWT_AUDIENCE`, `MONITOR_HEADERS_KEY`, `BIND_ADDR` (or `PORT`) and optional `DB_MAX_CONNECTIONS`, `JWKS_REFRESH_SECS`, `ALLOW_PRIVATE_TARGETS`, `SCHEDULER_ENABLED`, `SCHEDULER_TICK_SECS`, `CHECK_CONCURRENCY`, `ROLLUP_INTERVAL_SECS`, `CORS_ORIGIN`, `AUTO_MIGRATE`.
    pub fn from_env() -> Result<Self, String> {
        fn var(name: &str) -> Result<String, String> {
            std::env::var(name).map_err(|_| format!("missing env var {name}"))
        }
        let bind = std::env::var("BIND_ADDR")
            .ok()
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| match std::env::var("PORT") {
                Ok(p) if !p.trim().is_empty() => format!("0.0.0.0:{}", p.trim()),
                _ => "0.0.0.0:8080".to_string(),
            });
        let db_max_connections = match std::env::var("DB_MAX_CONNECTIONS") {
            Ok(v) => v
                .trim()
                .parse::<u32>()
                .map_err(|e| format!("invalid DB_MAX_CONNECTIONS {v:?}: {e}"))?
                .max(1),
            Err(_) => DEFAULT_DB_MAX_CONNECTIONS,
        };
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
        let scheduler_enabled = match std::env::var("SCHEDULER_ENABLED") {
            Ok(v) => matches!(v.trim().to_ascii_lowercase().as_str(), "true" | "1"),
            Err(_) => true,
        };
        let scheduler_tick_secs = match std::env::var("SCHEDULER_TICK_SECS") {
            Ok(v) => v
                .trim()
                .parse::<u64>()
                .map_err(|e| format!("invalid SCHEDULER_TICK_SECS {v:?}: {e}"))?
                .max(1),
            Err(_) => DEFAULT_SCHEDULER_TICK_SECS,
        };
        let check_concurrency = match std::env::var("CHECK_CONCURRENCY") {
            Ok(v) => v
                .trim()
                .parse::<usize>()
                .map_err(|e| format!("invalid CHECK_CONCURRENCY {v:?}: {e}"))?
                .max(1),
            Err(_) => DEFAULT_CHECK_CONCURRENCY,
        };
        let webhook_tick_secs = match std::env::var("WEBHOOK_TICK_SECS") {
            Ok(v) => v
                .trim()
                .parse::<u64>()
                .map_err(|e| format!("invalid WEBHOOK_TICK_SECS {v:?}: {e}"))?
                .max(1),
            Err(_) => DEFAULT_WEBHOOK_TICK_SECS,
        };
        let webhook_concurrency = match std::env::var("WEBHOOK_CONCURRENCY") {
            Ok(v) => v
                .trim()
                .parse::<usize>()
                .map_err(|e| format!("invalid WEBHOOK_CONCURRENCY {v:?}: {e}"))?
                .max(1),
            Err(_) => DEFAULT_WEBHOOK_CONCURRENCY,
        };
        let rollup_interval_secs = match std::env::var("ROLLUP_INTERVAL_SECS") {
            Ok(v) => v
                .trim()
                .parse::<u64>()
                .map_err(|e| format!("invalid ROLLUP_INTERVAL_SECS {v:?}: {e}"))?
                .max(1),
            Err(_) => DEFAULT_ROLLUP_INTERVAL_SECS,
        };
        let cors_origin = std::env::var("CORS_ORIGIN")
            .ok()
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty());
        let auto_migrate = match std::env::var("AUTO_MIGRATE") {
            Ok(v) => matches!(v.trim().to_ascii_lowercase().as_str(), "true" | "1"),
            Err(_) => false,
        };
        Ok(Self {
            jwks_refresh: Duration::from_secs(refresh.max(MIN_JWKS_REFRESH_SECS)),
            database_url: var("DATABASE_URL")?,
            db_max_connections,
            jwt_jwks_url: var("JWT_JWKS_URL")?,
            jwt_audience: var("JWT_AUDIENCE")?,
            bind_addr: bind
                .parse()
                .map_err(|e| format!("invalid BIND_ADDR {bind:?}: {e}"))?,
            monitor_headers_key,
            allow_private_targets,
            scheduler_enabled,
            scheduler_tick_secs,
            check_concurrency,
            webhook_tick_secs,
            webhook_concurrency,
            rollup_interval_secs,
            cors_origin,
            auto_migrate,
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
