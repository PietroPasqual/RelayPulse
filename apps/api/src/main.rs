use std::sync::Arc;
use std::time::Duration;

use relaypulse_api::{
    app_with_cors,
    auth::HttpJwksSource,
    rollups::run_rollup_loop,
    scheduler::{run_scheduler, SchedulerConfig},
    webhook_worker::{run_webhook_worker, WebhookWorkerConfig},
    AppState, Config, JwtConfig, SsrfPolicy, SystemResolver,
};
use sqlx::postgres::PgPoolOptions;
use tokio::sync::watch;
use tracing_subscriber::EnvFilter;

const CHECK_RETENTION_DAYS: i32 = 30;

async fn shutdown_signal() {
    let ctrl_c = async {
        tokio::signal::ctrl_c()
            .await
            .expect("failed to install Ctrl+C handler");
    };

    #[cfg(unix)]
    let terminate = async {
        tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
            .expect("failed to install SIGTERM handler")
            .recv()
            .await;
    };

    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        _ = ctrl_c => {},
        _ = terminate => {},
    }
}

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
        .max_connections(cfg.db_max_connections)
        .connect(&cfg.database_url)
        .await
        .expect("failed to connect to database");

    if cfg.auto_migrate {
        tracing::info!("AUTO_MIGRATE=true: running database migrations");
        if let Err(e) = sqlx::migrate!("../../migrations").run(&db).await {
            eprintln!("failed to run database migrations: {e}");
            std::process::exit(1);
        }
    }

    if let Err(e) = relaypulse_api::db::self_check(&db).await {
        eprintln!(
            "database not migrated or login role is not a member of relaypulse_app / relaypulse_worker: {e}\n\
             see README.md (run the migrations; GRANT relaypulse_app, relaypulse_worker TO <login role>)"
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

    let (shutdown_tx, shutdown_rx) = watch::channel(false);
    tokio::spawn(async move {
        shutdown_signal().await;
        tracing::info!("shutdown signal received");
        let _ = shutdown_tx.send(true);
    });

    let (scheduler_handle, rollup_handle, webhook_handle) = if cfg.scheduler_enabled {
        let mut sched_rx = shutdown_rx.clone();
        let sched_cfg = SchedulerConfig {
            tick: Duration::from_secs(cfg.scheduler_tick_secs),
            concurrency: cfg.check_concurrency,
        };
        tracing::info!(
            tick_secs = cfg.scheduler_tick_secs,
            concurrency = cfg.check_concurrency,
            "starting check scheduler"
        );
        let sched = tokio::spawn(run_scheduler(
            db.clone(),
            header_cipher.clone(),
            SystemResolver,
            ssrf,
            sched_cfg,
            async move {
                let _ = sched_rx.wait_for(|&v| v).await;
            },
        ));

        let mut rollup_rx = shutdown_rx.clone();
        tracing::info!(
            interval_secs = cfg.rollup_interval_secs,
            retention_days = CHECK_RETENTION_DAYS,
            "starting daily rollup and retention task"
        );
        let rollup = tokio::spawn(run_rollup_loop(
            db.clone(),
            Duration::from_secs(cfg.rollup_interval_secs),
            CHECK_RETENTION_DAYS,
            async move {
                let _ = rollup_rx.wait_for(|&v| v).await;
            },
        ));

        let mut webhook_rx = shutdown_rx.clone();
        let webhook_cfg = WebhookWorkerConfig {
            tick: Duration::from_secs(cfg.webhook_tick_secs),
            concurrency: cfg.webhook_concurrency,
        };
        tracing::info!(
            tick_secs = cfg.webhook_tick_secs,
            concurrency = cfg.webhook_concurrency,
            "starting webhook delivery worker"
        );
        let webhook = tokio::spawn(run_webhook_worker(
            db.clone(),
            header_cipher.clone(),
            SystemResolver,
            ssrf,
            webhook_cfg,
            async move {
                let _ = webhook_rx.wait_for(|&v| v).await;
            },
        ));

        (Some(sched), Some(rollup), Some(webhook))
    } else {
        tracing::info!("check scheduler disabled (SCHEDULER_ENABLED=false)");
        (None, None, None)
    };

    let state = AppState {
        db,
        jwt,
        header_cipher,
        ssrf,
        resolver,
    };
    let listener = tokio::net::TcpListener::bind(cfg.bind_addr)
        .await
        .expect("failed to bind");
    tracing::info!("listening on {}", cfg.bind_addr);

    let mut server_rx = shutdown_rx.clone();
    axum::serve(listener, app_with_cors(state, cfg.cors_origin.as_deref()))
        .with_graceful_shutdown(async move {
            let _ = server_rx.wait_for(|&v| v).await;
        })
        .await
        .expect("server error");

    if let Some(handle) = scheduler_handle {
        if let Err(e) = handle.await {
            tracing::error!(error = %e, "scheduler task panicked");
        }
    }
    if let Some(handle) = rollup_handle {
        if let Err(e) = handle.await {
            tracing::error!(error = %e, "rollup task panicked");
        }
    }
    if let Some(handle) = webhook_handle {
        if let Err(e) = handle.await {
            tracing::error!(error = %e, "webhook worker task panicked");
        }
    }
}
