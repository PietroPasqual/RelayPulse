mod common;

use std::net::SocketAddr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::http::StatusCode;
use axum::routing::get;
use axum::Router;
use relaypulse_api::scheduler::{run_scheduler, tick, SchedulerConfig};
use relaypulse_api::ssrf::{SsrfPolicy, SystemResolver};
use sqlx::PgPool;
use tokio::net::TcpListener;
use tokio::sync::{oneshot, Notify, Semaphore};
use uuid::Uuid;

async fn spawn_server(app: Router) -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    addr
}

async fn seed_monitor(
    pool: &PgPool,
    org_id: Uuid,
    url: &str,
    status: &str,
    timeout_ms: i32,
    failure_threshold: i32,
    headers_encrypted: Option<&[u8]>,
) -> Uuid {
    sqlx::query_scalar(
        "INSERT INTO monitors (
            organization_id, environment, name, url, interval_sec,
            timeout_ms, degraded_ms, status, next_check_at, failure_threshold, headers_encrypted
         )
         VALUES ($1, 'production', $2, $3, 60, $4, LEAST(1500, $4), $5, now() - interval '5 seconds', $6, $7)
         RETURNING id",
    )
    .bind(org_id)
    .bind(format!("mon-{}", Uuid::new_v4()))
    .bind(url)
    .bind(timeout_ms)
    .bind(status)
    .bind(failure_threshold)
    .bind(headers_encrypted)
    .fetch_one(pool)
    .await
    .unwrap()
}

#[sqlx::test(migrations = "../../migrations")]
async fn tick_runs_due_monitor_and_records_result(pool: PgPool) {
    let addr = spawn_server(Router::new().route("/", get(|| async { "ok" }))).await;
    let org = common::new_org(&pool).await;
    let id = seed_monitor(
        &pool,
        org,
        &format!("http://{addr}/"),
        "pending",
        5000,
        2,
        None,
    )
    .await;

    let sem = Arc::new(Semaphore::new(10));
    let handles = tick(
        pool.clone(),
        common::test_header_cipher(),
        SystemResolver,
        SsrfPolicy::permissive(),
        sem,
    )
    .await;
    assert_eq!(handles.len(), 1);
    for h in handles {
        h.await.unwrap();
    }

    let mon_status: String = sqlx::query_scalar("SELECT status FROM monitors WHERE id = $1")
        .bind(id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(mon_status, "up");

    let results: Vec<String> =
        sqlx::query_scalar("SELECT status FROM check_results WHERE monitor_id = $1")
            .bind(id)
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(results, vec!["up"]);
}

#[sqlx::test(migrations = "../../migrations")]
async fn two_failing_ticks_open_down(pool: PgPool) {
    let addr = spawn_server(Router::new().route(
        "/",
        get(|| async { (StatusCode::SERVICE_UNAVAILABLE, "unavailable") }),
    ))
    .await;
    let org = common::new_org(&pool).await;
    let id = seed_monitor(
        &pool,
        org,
        &format!("http://{addr}/"),
        "up",
        5000,
        2,
        None,
    )
    .await;

    let sem = Arc::new(Semaphore::new(10));
    let cipher = common::test_header_cipher();

    // First failing tick: soft fail, still up
    let handles = tick(
        pool.clone(),
        cipher.clone(),
        SystemResolver,
        SsrfPolicy::permissive(),
        sem.clone(),
    )
    .await;
    for h in handles {
        h.await.unwrap();
    }

    let status_after_first: String =
        sqlx::query_scalar("SELECT status FROM monitors WHERE id = $1")
            .bind(id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(status_after_first, "up");

    // Make due again
    sqlx::query("UPDATE monitors SET next_check_at = now() WHERE id = $1")
        .bind(id)
        .execute(&pool)
        .await
        .unwrap();

    // Second failing tick: opens down
    let handles = tick(
        pool.clone(),
        cipher,
        SystemResolver,
        SsrfPolicy::permissive(),
        sem,
    )
    .await;
    for h in handles {
        h.await.unwrap();
    }

    let (status_after_second, failures): (String, i32) =
        sqlx::query_as("SELECT status, consecutive_failures FROM monitors WHERE id = $1")
            .bind(id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(status_after_second, "down");
    assert_eq!(failures, 2);

    let count: i64 =
        sqlx::query_scalar("SELECT count(*) FROM check_results WHERE monitor_id = $1")
            .bind(id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(count, 2);
}

#[sqlx::test(migrations = "../../migrations")]
async fn concurrency_is_bounded(pool: PgPool) {
    let in_flight = Arc::new(AtomicUsize::new(0));
    let max_in_flight = Arc::new(AtomicUsize::new(0));

    let inf = in_flight.clone();
    let max_inf = max_in_flight.clone();
    let addr = spawn_server(Router::new().route(
        "/",
        get(move || {
            let inf = inf.clone();
            let max_inf = max_inf.clone();
            async move {
                let cur = inf.fetch_add(1, Ordering::SeqCst) + 1;
                max_inf.fetch_max(cur, Ordering::SeqCst);
                tokio::time::sleep(Duration::from_millis(80)).await;
                inf.fetch_sub(1, Ordering::SeqCst);
                "ok"
            }
        }),
    ))
    .await;

    let org = common::new_org(&pool).await;
    for _ in 0..10 {
        seed_monitor(
            &pool,
            org,
            &format!("http://{addr}/"),
            "pending",
            5000,
            2,
            None,
        )
        .await;
    }

    let sem = Arc::new(Semaphore::new(3));
    let cipher = common::test_header_cipher();
    let mut all_handles = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(10);

    loop {
        let handles = tick(
            pool.clone(),
            cipher.clone(),
            SystemResolver,
            SsrfPolicy::permissive(),
            sem.clone(),
        )
        .await;
        all_handles.extend(handles);

        let recorded: i64 =
            sqlx::query_scalar("SELECT count(*) FROM check_results WHERE organization_id = $1")
                .bind(org)
                .fetch_one(&pool)
                .await
                .unwrap();
        if recorded == 10 {
            break;
        }
        assert!(Instant::now() < deadline, "timed out waiting for 10 checks");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    for h in all_handles {
        h.await.unwrap();
    }

    assert!(max_in_flight.load(Ordering::SeqCst) <= 3);
    assert!(max_in_flight.load(Ordering::SeqCst) >= 1);
}

#[sqlx::test(migrations = "../../migrations")]
async fn hanging_target_does_not_block_other_monitors(pool: PgPool) {
    let slow_addr = spawn_server(Router::new().route(
        "/",
        get(|| async {
            tokio::time::sleep(Duration::from_secs(5)).await;
            "too late"
        }),
    ))
    .await;
    let fast_addr = spawn_server(Router::new().route("/", get(|| async { "fast" }))).await;

    let org = common::new_org(&pool).await;
    let slow_id = seed_monitor(
        &pool,
        org,
        &format!("http://{slow_addr}/"),
        "pending",
        1000,
        2,
        None,
    )
    .await;
    let fast_id = seed_monitor(
        &pool,
        org,
        &format!("http://{fast_addr}/"),
        "pending",
        5000,
        2,
        None,
    )
    .await;

    let sem = Arc::new(Semaphore::new(10));
    let start = Instant::now();
    let handles = tick(
        pool.clone(),
        common::test_header_cipher(),
        SystemResolver,
        SsrfPolicy::permissive(),
        sem,
    )
    .await;
    assert_eq!(handles.len(), 2);

    // Wait for fast monitor to be recorded BEFORE the slow monitor times out (1000ms).
    let deadline = Instant::now() + Duration::from_millis(700);
    loop {
        let fast_count: i64 =
            sqlx::query_scalar("SELECT count(*) FROM check_results WHERE monitor_id = $1")
                .bind(fast_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        if fast_count == 1 {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "fast monitor was not recorded before slow monitor timeout"
        );
        tokio::time::sleep(Duration::from_millis(15)).await;
    }

    let slow_count_while_fast_done: i64 =
        sqlx::query_scalar("SELECT count(*) FROM check_results WHERE monitor_id = $1")
            .bind(slow_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(
        slow_count_while_fast_done, 0,
        "slow monitor should still be in flight"
    );
    assert!(start.elapsed() < Duration::from_millis(900));

    for h in handles {
        h.await.unwrap();
    }

    let slow_error: Option<String> =
        sqlx::query_scalar("SELECT error_code FROM check_results WHERE monitor_id = $1")
            .bind(slow_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(slow_error.as_deref(), Some("timeout"));
}

#[sqlx::test(migrations = "../../migrations")]
async fn paused_during_flight_is_not_touched(pool: PgPool) {
    let started = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());

    let s = started.clone();
    let r = release.clone();
    let addr = spawn_server(Router::new().route(
        "/",
        get(move || {
            let s = s.clone();
            let r = r.clone();
            async move {
                s.notify_one();
                r.notified().await;
                "ok"
            }
        }),
    ))
    .await;

    let org = common::new_org(&pool).await;
    let id = seed_monitor(
        &pool,
        org,
        &format!("http://{addr}/"),
        "up",
        5000,
        2,
        None,
    )
    .await;

    let sem = Arc::new(Semaphore::new(10));
    let handles = tick(
        pool.clone(),
        common::test_header_cipher(),
        SystemResolver,
        SsrfPolicy::permissive(),
        sem,
    )
    .await;

    started.notified().await;

    sqlx::query("UPDATE monitors SET status = 'paused' WHERE id = $1")
        .bind(id)
        .execute(&pool)
        .await
        .unwrap();

    release.notify_one();

    for h in handles {
        h.await.unwrap();
    }

    let status: String = sqlx::query_scalar("SELECT status FROM monitors WHERE id = $1")
        .bind(id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(status, "paused");

    let count: i64 =
        sqlx::query_scalar("SELECT count(*) FROM check_results WHERE monitor_id = $1")
            .bind(id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(count, 0);
}

#[sqlx::test(migrations = "../../migrations")]
async fn deleted_during_flight_is_ok(pool: PgPool) {
    let started = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());

    let s = started.clone();
    let r = release.clone();
    let addr = spawn_server(Router::new().route(
        "/",
        get(move || {
            let s = s.clone();
            let r = r.clone();
            async move {
                s.notify_one();
                r.notified().await;
                "ok"
            }
        }),
    ))
    .await;

    let org = common::new_org(&pool).await;
    let id = seed_monitor(
        &pool,
        org,
        &format!("http://{addr}/"),
        "up",
        5000,
        2,
        None,
    )
    .await;

    let sem = Arc::new(Semaphore::new(10));
    let handles = tick(
        pool.clone(),
        common::test_header_cipher(),
        SystemResolver,
        SsrfPolicy::permissive(),
        sem,
    )
    .await;

    started.notified().await;

    sqlx::query("DELETE FROM monitors WHERE id = $1")
        .bind(id)
        .execute(&pool)
        .await
        .unwrap();

    release.notify_one();

    for h in handles {
        h.await.unwrap();
    }

    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM monitors WHERE id = $1")
        .bind(id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(count, 0);
}

#[sqlx::test(migrations = "../../migrations")]
async fn undecryptable_headers_recorded_as_config_error(pool: PgPool) {
    let org = common::new_org(&pool).await;
    let id = seed_monitor(
        &pool,
        org,
        "http://127.0.0.1:9999/",
        "pending",
        5000,
        2,
        Some(b"corrupt-ciphertext"),
    )
    .await;

    let sem = Arc::new(Semaphore::new(10));
    let handles = tick(
        pool.clone(),
        common::test_header_cipher(),
        SystemResolver,
        SsrfPolicy::permissive(),
        sem,
    )
    .await;
    for h in handles {
        h.await.unwrap();
    }

    let (status, error_code): (String, Option<String>) = sqlx::query_as(
        "SELECT status, error_code FROM check_results WHERE monitor_id = $1",
    )
    .bind(id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(status, "fail");
    assert_eq!(error_code.as_deref(), Some("config_error"));
}

#[sqlx::test(migrations = "../../migrations")]
async fn scheduler_loop_stops_on_shutdown(pool: PgPool) {
    let addr = spawn_server(Router::new().route("/", get(|| async { "ok" }))).await;
    let org = common::new_org(&pool).await;
    let id = seed_monitor(
        &pool,
        org,
        &format!("http://{addr}/"),
        "pending",
        5000,
        2,
        None,
    )
    .await;

    let (tx, rx) = oneshot::channel::<()>();
    let cfg = SchedulerConfig {
        tick: Duration::from_millis(20),
        concurrency: 5,
    };

    let sched_handle = tokio::spawn(run_scheduler(
        pool.clone(),
        common::test_header_cipher(),
        SystemResolver,
        SsrfPolicy::permissive(),
        cfg,
        async move {
            let _ = rx.await;
        },
    ));

    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let count: i64 =
            sqlx::query_scalar("SELECT count(*) FROM check_results WHERE monitor_id = $1")
                .bind(id)
                .fetch_one(&pool)
                .await
                .unwrap();
        if count >= 1 {
            break;
        }
        assert!(Instant::now() < deadline, "scheduler did not run check");
        tokio::time::sleep(Duration::from_millis(15)).await;
    }

    let _ = tx.send(());
    tokio::time::timeout(Duration::from_secs(2), sched_handle)
        .await
        .expect("scheduler did not stop on shutdown")
        .unwrap();
}
