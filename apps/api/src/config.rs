use std::{
    net::SocketAddr,
    sync::{Arc, RwLock},
};

use jsonwebtoken::jwk::JwkSet;

#[derive(Debug, Clone)]
pub struct Config {
    pub database_url: String,
    pub jwt_jwks_url: String,
    pub jwt_audience: String,
    pub bind_addr: SocketAddr,
}

impl Config {
    /// Reads `DATABASE_URL`, `JWT_JWKS_URL`, `JWT_AUDIENCE`, `BIND_ADDR`.
    pub fn from_env() -> Result<Self, String> {
        fn var(name: &str) -> Result<String, String> {
            std::env::var(name).map_err(|_| format!("missing env var {name}"))
        }
        let bind = std::env::var("BIND_ADDR").unwrap_or_else(|_| "0.0.0.0:8080".to_string());
        Ok(Self {
            database_url: var("DATABASE_URL")?,
            jwt_jwks_url: var("JWT_JWKS_URL")?,
            jwt_audience: var("JWT_AUDIENCE")?,
            bind_addr: bind
                .parse()
                .map_err(|e| format!("invalid BIND_ADDR {bind:?}: {e}"))?,
        })
    }
}

/// JWT validation settings. Behavior is filled in by the auth task.
#[derive(Clone)]
pub struct JwtConfig {
    pub audience: String,
    pub jwks: Arc<RwLock<JwkSet>>,
}

impl JwtConfig {
    pub fn new(audience: String) -> Self {
        Self {
            audience,
            jwks: Arc::new(RwLock::new(JwkSet { keys: vec![] })),
        }
    }
}
