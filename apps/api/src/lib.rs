pub mod auth;
pub mod backoff;
pub mod checker;
pub mod config;
pub mod crypto;
pub mod db;
pub mod error;
pub mod extract;
pub mod metrics;
pub mod monitor_input;
pub mod monitor_state;
pub mod rbac;
pub mod rollups;
pub mod routes;
pub mod scheduler;
pub mod ssrf;
pub mod tls_check;
pub mod transitions;
pub mod webhook_crypto;
pub mod webhook_events;
pub mod webhook_worker;

use std::sync::Arc;

use axum::{routing::get, Router};
use sqlx::PgPool;
use tower_http::trace::TraceLayer;

pub use config::{Config, JwksSource, JwtConfig};
pub use crypto::{CryptoError, HeaderCipher};
pub use error::ApiError;
pub use ssrf::{SsrfPolicy, SystemResolver};

#[derive(Clone)]
pub struct AppState {
    pub db: PgPool,
    pub jwt: JwtConfig,
    pub header_cipher: Arc<HeaderCipher>,
    pub ssrf: SsrfPolicy,
    pub resolver: Arc<SystemResolver>,
}

async fn healthz() -> &'static str {
    "ok"
}

async fn fallback() -> ApiError {
    ApiError::NotFound
}

async fn method_not_allowed() -> ApiError {
    ApiError::MethodNotAllowed
}

pub fn app(state: AppState) -> Router {
    Router::new()
        .route("/healthz", get(healthz))
        .merge(routes::router())
        .fallback(fallback)
        .method_not_allowed_fallback(method_not_allowed)
        .layer(TraceLayer::new_for_http())
        .with_state(state)
}
