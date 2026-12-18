mod common;

use std::collections::BTreeMap;
use std::net::{IpAddr, Ipv4Addr};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use axum::routing::get;
use axum::Router;
use common::new_org;
use rcgen::{CertificateParams, KeyPair};
use relaypulse_api::checker::{run_check, CheckResult, CheckTarget};
use relaypulse_api::db::with_worker;
use relaypulse_api::monitor_state::Outcome;
use relaypulse_api::scheduler::persist_result;
use relaypulse_api::ssrf::{Resolver, SsrfPolicy};
use relaypulse_api::tls_check::{days_until_expiry, expiry_bucket};
use serde_json::Value;
use sqlx::{PgPool, Row};
use tokio::net::TcpListener;
use url::Url;
use uuid::Uuid;

struct LoopbackResolver;

impl Resolver for LoopbackResolver {
    async fn lookup(&self, _host: &str, _port: u16) -> std::io::Result<Vec<IpAddr>> {
        Ok(vec![IpAddr::V4(Ipv4Addr::LOCALHOST)])
    }
}

fn generate_cert_der(days_from_now: i64, now_unix: i64) -> Vec<u8> {
    let mut params = CertificateParams::new(vec!["example.com".to_string()]).unwrap();
    let not_before = rcgen::date_time_ymd(2020, 1, 1);
    let expiry_secs = now_unix + days_from_now * 86_400;
    let expiry = time_from_unix(expiry_secs);
    params.not_before = not_before;
    params.not_after = expiry;
    let key_pair = KeyPair::generate().unwrap();
    let cert = params.self_signed(&key_pair).unwrap();
    cert.der().to_vec()
}

fn time_from_unix(unix_secs: i64) -> time::OffsetDateTime {
    time::OffsetDateTime::from_unix_timestamp(unix_secs).unwrap()
}

async fn insert_cert_endpoint(pool: &PgPool, org_id: Uuid) -> Uuid {
    sqlx::query_scalar(
        "INSERT INTO webhook_endpoints \
         (organization_id, environment, url, subscribed_events, secret_encrypted, status) \
         VALUES ($1, 'production', $2, $3, $4, 'active') RETURNING id",
    )
    .bind(org_id)
    .bind(format!("https://hooks.example.com/{}", Uuid::new_v4()))
    .bind(vec!["cert.expiring".to_string()])
    .bind(b"encrypted-secret".as_slice())
    .fetch_one(pool)
    .await
    .unwrap()
}

async fn seed_https_monitor(pool: &PgPool, org_id: Uuid, name: &str, url: &str) -> Uuid {
    sqlx::query_scalar(
        "INSERT INTO monitors (
            organization_id, environment, name, url, interval_sec,
            status, next_check_at
         )
         VALUES ($1, 'production', $2, $3, 60, 'up', now())
         RETURNING id",
    )
    .bind(org_id)
    .bind(name)
    .bind(url)
    .fetch_one(pool)
    .await
    .unwrap()
}

fn up_result_with_cert(tls_ms: Option<u32>, cert_days_remaining: Option<i64>) -> CheckResult {
    CheckResult {
        outcome: Outcome::Up,
        http_status: Some(200),
        latency_ms: Some(42),
        dns_ms: Some(5),
        tls_ms,
        ttfb_ms: Some(30),
        cert_days_remaining,
        error_code: None,
        error_message: None,
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn expiring_cert_14_and_7_days_emits_cert_expiring_once(pool: PgPool) {
    let now_unix = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64;

    // Verify x509-parser + expiry_bucket logic with generated certs
    let der_14 = generate_cert_der(14, now_unix);
    let days_14 = days_until_expiry(&der_14, now_unix).unwrap();
    assert_eq!(days_14, 14);
    assert_eq!(expiry_bucket(days_14), Some(14));

    let der_12 = generate_cert_der(12, now_unix);
    let days_12 = days_until_expiry(&der_12, now_unix).unwrap();
    assert_eq!(days_12, 12);
    assert_eq!(expiry_bucket(days_12), Some(14));

    let der_7 = generate_cert_der(7, now_unix);
    let days_7 = days_until_expiry(&der_7, now_unix).unwrap();
    assert_eq!(days_7, 7);
    assert_eq!(expiry_bucket(days_7), Some(7));

    let der_60 = generate_cert_der(60, now_unix);
    let days_60 = days_until_expiry(&der_60, now_unix).unwrap();
    assert_eq!(days_60, 60);
    assert_eq!(expiry_bucket(days_60), None);

    let org_id = new_org(&pool).await;
    let _ep_id = insert_cert_endpoint(&pool, org_id).await;
    let monitor_name = format!("tls-mon-{}", Uuid::new_v4());
    let target_url = "https://api.example.com/health";
    let monitor_id = seed_https_monitor(&pool, org_id, &monitor_name, target_url).await;

    // 1. 14 days remaining -> emits once for bucket 14
    persist_result(&pool, monitor_id, &up_result_with_cert(Some(12), Some(14)))
        .await
        .unwrap();

    let mut tx = with_worker(&pool).await.unwrap();
    let events: Vec<(Uuid, Value)> = sqlx::query(
        "SELECT id, payload FROM webhook_events \
         WHERE organization_id = $1 AND type = 'cert.expiring' \
         ORDER BY created_at ASC",
    )
    .bind(org_id)
    .fetch_all(&mut *tx)
    .await
    .unwrap()
    .into_iter()
    .map(|r| (r.get("id"), r.get("payload")))
    .collect();
    let last_alert: Option<i32> =
        sqlx::query_scalar("SELECT last_cert_alert_days FROM monitors WHERE id = $1")
            .bind(monitor_id)
            .fetch_one(&mut *tx)
            .await
            .unwrap();
    tx.commit().await.unwrap();

    assert_eq!(events.len(), 1);
    assert_eq!(last_alert, Some(14));
    assert_eq!(events[0].1["data"]["monitor_id"], monitor_id.to_string());
    assert_eq!(events[0].1["data"]["monitor_name"], monitor_name);
    assert_eq!(events[0].1["data"]["target_url"], target_url);
    assert_eq!(events[0].1["data"]["days_remaining"], 14);
    assert_eq!(events[0].1["data"]["threshold_days"], 14);

    // 2. Repeated check at 12 days -> still in bucket 14, must NOT duplicate
    persist_result(&pool, monitor_id, &up_result_with_cert(Some(11), Some(12)))
        .await
        .unwrap();

    let mut tx = with_worker(&pool).await.unwrap();
    let count_after_12: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM webhook_events WHERE organization_id = $1 AND type = 'cert.expiring'",
    )
    .bind(org_id)
    .fetch_one(&mut *tx)
    .await
    .unwrap();
    tx.commit().await.unwrap();
    assert_eq!(count_after_12, 1);

    // 3. Drops to 7 days -> emits once for bucket 7
    persist_result(&pool, monitor_id, &up_result_with_cert(Some(10), Some(7)))
        .await
        .unwrap();

    let mut tx = with_worker(&pool).await.unwrap();
    let events: Vec<Value> = sqlx::query_scalar(
        "SELECT payload FROM webhook_events \
         WHERE organization_id = $1 AND type = 'cert.expiring' \
         ORDER BY created_at ASC",
    )
    .bind(org_id)
    .fetch_all(&mut *tx)
    .await
    .unwrap();
    let last_alert: Option<i32> =
        sqlx::query_scalar("SELECT last_cert_alert_days FROM monitors WHERE id = $1")
            .bind(monitor_id)
            .fetch_one(&mut *tx)
            .await
            .unwrap();
    tx.commit().await.unwrap();

    assert_eq!(events.len(), 2);
    assert_eq!(last_alert, Some(7));
    assert_eq!(events[1]["data"]["days_remaining"], 7);
    assert_eq!(events[1]["data"]["threshold_days"], 7);

    // 4. Renewed > 14 days -> resets last_cert_alert_days to NULL
    persist_result(&pool, monitor_id, &up_result_with_cert(Some(10), Some(60)))
        .await
        .unwrap();

    let mut tx = with_worker(&pool).await.unwrap();
    let last_alert: Option<i32> =
        sqlx::query_scalar("SELECT last_cert_alert_days FROM monitors WHERE id = $1")
            .bind(monitor_id)
            .fetch_one(&mut *tx)
            .await
            .unwrap();
    let count_after_renew: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM webhook_events WHERE organization_id = $1 AND type = 'cert.expiring'",
    )
    .bind(org_id)
    .fetch_one(&mut *tx)
    .await
    .unwrap();
    tx.commit().await.unwrap();

    assert_eq!(last_alert, None);
    assert_eq!(count_after_renew, 2);

    // 5. After renewal reset, dropping to 14 days emits again
    persist_result(&pool, monitor_id, &up_result_with_cert(Some(10), Some(14)))
        .await
        .unwrap();

    let mut tx = with_worker(&pool).await.unwrap();
    let count_after_second_14: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM webhook_events WHERE organization_id = $1 AND type = 'cert.expiring'",
    )
    .bind(org_id)
    .fetch_one(&mut *tx)
    .await
    .unwrap();
    tx.commit().await.unwrap();
    assert_eq!(count_after_second_14, 3);
}

#[sqlx::test(migrations = "../../migrations")]
async fn healthy_cert_emits_nothing(pool: PgPool) {
    let now_unix = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64;
    let der_90 = generate_cert_der(90, now_unix);
    let days_90 = days_until_expiry(&der_90, now_unix).unwrap();
    assert_eq!(days_90, 90);
    assert_eq!(expiry_bucket(days_90), None);

    let org_id = new_org(&pool).await;
    let _ep_id = insert_cert_endpoint(&pool, org_id).await;
    let monitor_id =
        seed_https_monitor(&pool, org_id, "healthy-tls", "https://healthy.example.com").await;

    persist_result(&pool, monitor_id, &up_result_with_cert(Some(15), Some(days_90)))
        .await
        .unwrap();

    let mut tx = with_worker(&pool).await.unwrap();
    let event_count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM webhook_events WHERE organization_id = $1 AND type = 'cert.expiring'",
    )
    .bind(org_id)
    .fetch_one(&mut *tx)
    .await
    .unwrap();
    let last_alert: Option<i32> =
        sqlx::query_scalar("SELECT last_cert_alert_days FROM monitors WHERE id = $1")
            .bind(monitor_id)
            .fetch_one(&mut *tx)
            .await
            .unwrap();
    tx.commit().await.unwrap();

    assert_eq!(event_count, 0);
    assert_eq!(last_alert, None);
}

#[sqlx::test(migrations = "../../migrations")]
async fn http_monitor_skips_tls_check(pool: PgPool) {
    let app = Router::new().route("/health", get(|| async { "ok" }));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });

    let url = Url::parse(&format!("http://localhost:{}/health", addr.port())).unwrap();
    let target = CheckTarget {
        url: url.clone(),
        method: reqwest::Method::GET,
        headers: BTreeMap::new(),
        body: None,
        timeout: Duration::from_secs(5),
        expected_status: (200, 299),
        expect_body_contains: None,
        expect_json_pointer: None,
        expect_json_value: None,
        degraded_ms: 1500,
    };

    let result = run_check(&target, &LoopbackResolver, &SsrfPolicy::permissive()).await;
    assert_eq!(result.outcome, Outcome::Up);
    assert_eq!(result.tls_ms, None);
    assert_eq!(result.cert_days_remaining, None);

    let org_id = new_org(&pool).await;
    let _ep_id = insert_cert_endpoint(&pool, org_id).await;
    let monitor_id = seed_https_monitor(&pool, org_id, "plain-http", url.as_str()).await;

    persist_result(&pool, monitor_id, &result).await.unwrap();

    let mut tx = with_worker(&pool).await.unwrap();
    let event_count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM webhook_events WHERE organization_id = $1 AND type = 'cert.expiring'",
    )
    .bind(org_id)
    .fetch_one(&mut *tx)
    .await
    .unwrap();
    let tls_ms: Option<i32> = sqlx::query_scalar(
        "SELECT tls_ms FROM check_results WHERE monitor_id = $1 ORDER BY id DESC LIMIT 1",
    )
    .bind(monitor_id)
    .fetch_one(&mut *tx)
    .await
    .unwrap();
    tx.commit().await.unwrap();

    assert_eq!(event_count, 0);
    assert_eq!(tls_ms, None);
}
