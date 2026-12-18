pub mod audit;
pub mod auth;
pub mod backoff;
pub mod checker;
pub mod config;
pub mod crypto;
pub mod db;
pub mod error;
pub mod extract;
pub mod idempotency;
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

use axum::{
    http::{header, HeaderName, HeaderValue, Method},
    routing::get,
    Router,
};
use sqlx::PgPool;
use tower_http::{
    cors::{AllowOrigin, CorsLayer},
    trace::TraceLayer,
};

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

fn build_cors_layer(cors_origin: Option<&str>) -> CorsLayer {
    let allow_origin = match cors_origin.map(str::trim).filter(|s| !s.is_empty()) {
        None | Some("*") => AllowOrigin::any(),
        Some(raw) => {
            let origins: Vec<HeaderValue> = raw
                .split(',')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .filter_map(|s| HeaderValue::from_str(s).ok())
                .collect();
            if origins.is_empty() {
                AllowOrigin::any()
            } else if origins.len() == 1 {
                AllowOrigin::exact(origins.into_iter().next().unwrap())
            } else {
                AllowOrigin::list(origins)
            }
        }
    };

    CorsLayer::new()
        .allow_origin(allow_origin)
        .allow_methods([
            Method::GET,
            Method::POST,
            Method::PATCH,
            Method::DELETE,
            Method::OPTIONS,
        ])
        .allow_headers([
            header::AUTHORIZATION,
            header::CONTENT_TYPE,
            HeaderName::from_static("idempotency-key"),
            HeaderName::from_static("x-chaos-key"),
        ])
}

pub fn app(state: AppState) -> Router {
    app_with_cors(state, None)
}

pub fn app_with_cors(state: AppState, cors_origin: Option<&str>) -> Router {
    Router::new()
        .route("/healthz", get(healthz))
        .merge(routes::router())
        .fallback(fallback)
        .method_not_allowed_fallback(method_not_allowed)
        .layer(build_cors_layer(cors_origin))
        .layer(TraceLayer::new_for_http())
        .with_state(state)
}
