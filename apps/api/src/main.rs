use relaypulse_api::{app, AppState, Config, JwtConfig};
use sqlx::postgres::PgPoolOptions;

#[tokio::main]
async fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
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
    let state = AppState { db, jwt: JwtConfig::new(cfg.jwt_audience.clone()) };
    let listener = tokio::net::TcpListener::bind(cfg.bind_addr)
        .await
        .expect("failed to bind");
    tracing::info!("listening on {}", cfg.bind_addr);
    axum::serve(listener, app(state)).await.expect("server error");
}
