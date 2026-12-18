pub mod auth;
pub mod config;
pub mod error;
pub mod rbac;

use axum::{routing::get, Router};
use sqlx::PgPool;
use tower_http::trace::TraceLayer;

pub use config::{Config, JwksSource, JwtConfig};
pub use error::ApiError;

#[derive(Clone)]
pub struct AppState {
    pub db: PgPool,
    pub jwt: JwtConfig,
}

async fn healthz() -> &'static str {
    "ok"
}

async fn fallback() -> ApiError {
    ApiError::NotFound
}

pub fn app(state: AppState) -> Router {
    Router::new()
        .route("/healthz", get(healthz))
        .fallback(fallback)
        .layer(TraceLayer::new_for_http())
        .with_state(state)
}
