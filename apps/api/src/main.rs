use std::sync::Arc;

use relaypulse_api::{
    app, auth::HttpJwksSource, AppState, Config, JwtConfig, SsrfPolicy, SystemResolver,
};
use sqlx::postgres::PgPoolOptions;
use tracing_subscriber::EnvFilter;

#[tokio::main]
async fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()))
        .init();
    let cfg = Config::from_env().unwrap_or_else(|e| {
        eprintln!("config error: {e}");
        std::process::exit(1);
    });
    let db = PgPoolOptions::new()
        .max_connections(10)
        .connect(&cfg.database_url)
        .await
        .expect("failed to connect to database");

    if let Err(e) = relaypulse_api::db::self_check(&db).await {
        eprintln!(
            "database not migrated or login role is not a member of relaypulse_app: {e}\n\
             see apps/api/README.md (run the migrations; GRANT relaypulse_app TO <login role>)"
        );
        std::process::exit(1);
    }

    let source = Arc::new(HttpJwksSource::new(cfg.jwt_jwks_url.clone()).unwrap_or_else(|e| {
        eprintln!("jwks setup error: {e}");
        std::process::exit(1);
    }));
    let jwt = JwtConfig::new(cfg.jwt_audience.clone()).with_source(source.clone());
    if let Err(e) = jwt.load_from(source.as_ref()).await {
        eprintln!("failed to fetch JWKS from JWT_JWKS_URL at startup: {e}");
        std::process::exit(1);
    }

    relaypulse_api::auth::spawn_jwks_refresh(jwt.clone(), source.clone(), cfg.jwks_refresh);

    let header_cipher = Arc::new(cfg.monitor_headers_key);
    let ssrf = if cfg.allow_private_targets {
        SsrfPolicy::permissive()
    } else {
        SsrfPolicy::strict()
    };
    let resolver = Arc::new(SystemResolver);
    let state = AppState { db, jwt, header_cipher, ssrf, resolver };
    let listener = tokio::net::TcpListener::bind(cfg.bind_addr)
        .await
        .expect("failed to bind");
    tracing::info!("listening on {}", cfg.bind_addr);
    axum::serve(listener, app(state)).await.expect("server error");
}
