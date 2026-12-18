mod common;

use std::collections::HashSet;
use std::sync::{Arc, Mutex};

use axum::{
    body::Bytes,
    extract::State,
    http::{HeaderMap, StatusCode},
    routing::post,
    Router,
};
use common::{new_org, test_header_cipher};
use relaypulse_api::db::with_worker;
use relaypulse_api::rbac::Env;
use relaypulse_api::ssrf::{SsrfPolicy, SystemResolver};
use relaypulse_api::webhook_crypto::{generate_secret, verify_signature};
use relaypulse_api::webhook_events::emit_event;
use relaypulse_api::webhook_worker::{
    claim_deliveries, deliver_one, reclaim_expired_leases,
};
use serde_json::{json, Value};
use sqlx::{PgPool, Row};
use tokio::net::TcpListener;
use uuid::Uuid;

#[derive(Clone)]
struct CapturedRequest {
    headers: HeaderMap,
    body: Vec<u8>,
}

async fn spawn_mock_receiver(
    status: StatusCode,
    response_body: &'static str,
) -> (String, Arc<Mutex<Vec<CapturedRequest>>>) {
    let captured = Arc::new(Mutex::new(Vec::new()));
    let state = captured.clone();

    let app = Router::new()
        .route(
            "/hook",
            post(
                move |State(cap): State<Arc<Mutex<Vec<CapturedRequest>>>>,
                      headers: HeaderMap,
                      body: Bytes| async move {
                    cap.lock().unwrap().push(CapturedRequest {
                        headers,
                        body: body.to_vec(),
                    });
                    (status, response_body)
                },
            ),
        )
        .with_state(state);

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });

    (format!("http://{addr}/hook"), captured)
}

async fn insert_endpoint(
    pool: &PgPool,
    org_id: Uuid,
    url: &str,
    secret_encrypted: &[u8],
    prev_secret_encrypted: Option<&[u8]>,
    grace_hours: Option<i32>,
) -> Uuid {
    sqlx::query_scalar(
        "INSERT INTO webhook_endpoints (
            organization_id, environment, url, subscribed_events,
            secret_encrypted, previous_secret_encrypted, secret_grace_until, status
         )
         VALUES (
            $1, 'production', $2, ARRAY['incident.opened']::text[],
            $3, $4,
            CASE WHEN $5::int IS NOT NULL THEN now() + ($5 * interval '1 hour') ELSE NULL END,
            'active'
         )
         RETURNING id",
    )
    .bind(org_id)
    .bind(url)
    .bind(secret_encrypted)
    .bind(prev_secret_encrypted)
    .bind(grace_hours)
    .fetch_one(pool)
    .await
    .unwrap()
}

async fn emit_test_event(pool: &PgPool, org_id: Uuid) -> Uuid {
    let mut tx = with_worker(pool).await.unwrap();
    let event_id = emit_event(
        &mut tx,
        org_id,
        Env::Production,
        "incident.opened",
        json!({ "incident_id": Uuid::new_v4() }),
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    event_id
}

#[sqlx::test(migrations = "../../migrations")]
async fn deliver_200_signs_valid_hmac_and_marks_delivered(pool: PgPool) {
    let org_id = new_org(&pool).await;
    let cipher = test_header_cipher();
    let secret = generate_secret();
    let enc_secret = cipher.encrypt_secret(&secret).unwrap();

    let (url, captured) = spawn_mock_receiver(StatusCode::OK, "ok").await;
    let ep_id = insert_endpoint(&pool, org_id, &url, &enc_secret, None, None).await;
    emit_test_event(&pool, org_id).await;

    let claimed = claim_deliveries(&pool, 10).await.unwrap();
    assert_eq!(claimed.len(), 1);
    let d = &claimed[0];
    assert_eq!(d.endpoint_id, ep_id);

    deliver_one(&pool, &cipher, &SystemResolver, &SsrfPolicy::permissive(), d)
        .await
        .unwrap();

    let sig_hdr = {
        let reqs = captured.lock().unwrap();
        assert_eq!(reqs.len(), 1);
        let req = &reqs[0];
        let delivery_id_hdr = req
            .headers
            .get("x-relaypulse-delivery-id")
            .unwrap()
            .to_str()
            .unwrap();
        assert_eq!(delivery_id_hdr, d.id.to_string());
        assert_eq!(
            req.headers
                .get("x-relaypulse-event")
                .unwrap()
                .to_str()
                .unwrap(),
            "incident.opened"
        );
        let ts: i64 = req
            .headers
            .get("x-relaypulse-timestamp")
            .unwrap()
            .to_str()
            .unwrap()
            .parse()
            .unwrap();
        let sig_hdr = req
            .headers
            .get("x-relaypulse-signature")
            .unwrap()
            .to_str()
            .unwrap()
            .to_string();
        assert!(verify_signature(&sig_hdr, &secret, &req.body, ts, 300));
        sig_hdr
    };

    let row = sqlx::query(
        "SELECT status, attempt_count, last_http_status, locked_until
         FROM webhook_deliveries WHERE id = $1",
    )
    .bind(d.id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(row.get::<String, _>("status"), "delivered");
    assert_eq!(row.get::<i32, _>("attempt_count"), 1);
    assert_eq!(row.get::<Option<i32>, _>("last_http_status"), Some(200));
    assert!(row.get::<Option<sqlx::types::chrono::DateTime<sqlx::types::chrono::Utc>>, _>("locked_until").is_none());

    let attempt = sqlx::query(
        "SELECT attempt_number, request_headers, response_status, response_body_preview, error_reason
         FROM webhook_delivery_attempts WHERE delivery_id = $1",
    )
    .bind(d.id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(attempt.get::<i32, _>("attempt_number"), 1);
    assert_eq!(attempt.get::<Option<i32>, _>("response_status"), Some(200));
    assert_eq!(
        attempt.get::<Option<String>, _>("response_body_preview").as_deref(),
        Some("ok")
    );
    assert!(attempt.get::<Option<String>, _>("error_reason").is_none());
    let req_hdrs: Value = attempt.get("request_headers");
    let logged_sig = req_hdrs["x-relaypulse-signature"].as_str().unwrap();
    assert_ne!(logged_sig, sig_hdr);
}

#[sqlx::test(migrations = "../../migrations")]
async fn dual_secret_during_grace_period_sends_two_signatures(pool: PgPool) {
    let org_id = new_org(&pool).await;
    let cipher = test_header_cipher();
    let new_secret = generate_secret();
    let old_secret = generate_secret();
    let enc_new = cipher.encrypt_secret(&new_secret).unwrap();
    let enc_old = cipher.encrypt_secret(&old_secret).unwrap();

    let (url, captured) = spawn_mock_receiver(StatusCode::OK, "ok").await;
    insert_endpoint(&pool, org_id, &url, &enc_new, Some(&enc_old), Some(24)).await;
    emit_test_event(&pool, org_id).await;

    let claimed = claim_deliveries(&pool, 10).await.unwrap();
    assert_eq!(claimed.len(), 1);
    deliver_one(
        &pool,
        &cipher,
        &SystemResolver,
        &SsrfPolicy::permissive(),
        &claimed[0],
    )
    .await
    .unwrap();

    let reqs = captured.lock().unwrap();
    assert_eq!(reqs.len(), 1);
    let sig_hdr = reqs[0]
        .headers
        .get("x-relaypulse-signature")
        .unwrap()
        .to_str()
        .unwrap();
    let ts: i64 = reqs[0]
        .headers
        .get("x-relaypulse-timestamp")
        .unwrap()
        .to_str()
        .unwrap()
        .parse()
        .unwrap();
    assert_eq!(sig_hdr.matches("v1=").count(), 2);
    assert!(verify_signature(sig_hdr, &new_secret, &reqs[0].body, ts, 300));
    assert!(verify_signature(sig_hdr, &old_secret, &reqs[0].body, ts, 300));
}

#[sqlx::test(migrations = "../../migrations")]
async fn http_503_schedules_retry_with_backoff(pool: PgPool) {
    let org_id = new_org(&pool).await;
    let cipher = test_header_cipher();
    let enc_secret = cipher.encrypt_secret(&generate_secret()).unwrap();

    let (url, _) = spawn_mock_receiver(StatusCode::SERVICE_UNAVAILABLE, "busy").await;
    insert_endpoint(&pool, org_id, &url, &enc_secret, None, None).await;
    emit_test_event(&pool, org_id).await;

    let claimed = claim_deliveries(&pool, 10).await.unwrap();
    assert_eq!(claimed.len(), 1);
    deliver_one(
        &pool,
        &cipher,
        &SystemResolver,
        &SsrfPolicy::permissive(),
        &claimed[0],
    )
    .await
    .unwrap();

    let row = sqlx::query(
        "SELECT status, attempt_count, last_http_status, locked_until,
                next_attempt_at > now() + interval '7 seconds' AS has_backoff
         FROM webhook_deliveries WHERE id = $1",
    )
    .bind(claimed[0].id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(row.get::<String, _>("status"), "retrying");
    assert_eq!(row.get::<i32, _>("attempt_count"), 1);
    assert_eq!(row.get::<Option<i32>, _>("last_http_status"), Some(503));
    assert!(row.get::<Option<sqlx::types::chrono::DateTime<sqlx::types::chrono::Utc>>, _>("locked_until").is_none());
    assert!(row.get::<bool, _>("has_backoff"));
}

#[sqlx::test(migrations = "../../migrations")]
async fn seventh_failure_moves_to_dead_letter(pool: PgPool) {
    let org_id = new_org(&pool).await;
    let cipher = test_header_cipher();
    let enc_secret = cipher.encrypt_secret(&generate_secret()).unwrap();

    let (url, _) = spawn_mock_receiver(StatusCode::INTERNAL_SERVER_ERROR, "boom").await;
    let ep_id = insert_endpoint(&pool, org_id, &url, &enc_secret, None, None).await;
    emit_test_event(&pool, org_id).await;

    sqlx::query(
        "UPDATE webhook_deliveries
         SET status = 'retrying', attempt_count = 6, next_attempt_at = now() - interval '1 second'
         WHERE endpoint_id = $1",
    )
    .bind(ep_id)
    .execute(&pool)
    .await
    .unwrap();

    let claimed = claim_deliveries(&pool, 10).await.unwrap();
    assert_eq!(claimed.len(), 1);
    deliver_one(
        &pool,
        &cipher,
        &SystemResolver,
        &SsrfPolicy::permissive(),
        &claimed[0],
    )
    .await
    .unwrap();

    let row = sqlx::query(
        "SELECT status, attempt_count, last_http_status FROM webhook_deliveries WHERE id = $1",
    )
    .bind(claimed[0].id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(row.get::<String, _>("status"), "dead_letter");
    assert_eq!(row.get::<i32, _>("attempt_count"), 7);
    assert_eq!(row.get::<Option<i32>, _>("last_http_status"), Some(500));

    let ep = sqlx::query(
        "SELECT consecutive_dlq_count, status FROM webhook_endpoints WHERE id = $1",
    )
    .bind(ep_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(ep.get::<i32, _>("consecutive_dlq_count"), 1);
    assert_eq!(ep.get::<String, _>("status"), "active");
}

#[sqlx::test(migrations = "../../migrations")]
async fn ssrf_target_moves_directly_to_dead_letter_without_retry(pool: PgPool) {
    let org_id = new_org(&pool).await;
    let cipher = test_header_cipher();
    let enc_secret = cipher.encrypt_secret(&generate_secret()).unwrap();

    let ep_id = insert_endpoint(
        &pool,
        org_id,
        "http://169.254.169.254/latest/meta-data/",
        &enc_secret,
        None,
        None,
    )
    .await;
    emit_test_event(&pool, org_id).await;

    let claimed = claim_deliveries(&pool, 10).await.unwrap();
    assert_eq!(claimed.len(), 1);
    deliver_one(
        &pool,
        &cipher,
        &SystemResolver,
        &SsrfPolicy::strict(),
        &claimed[0],
    )
    .await
    .unwrap();

    let row = sqlx::query(
        "SELECT status, attempt_count FROM webhook_deliveries WHERE id = $1",
    )
    .bind(claimed[0].id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(row.get::<String, _>("status"), "dead_letter");
    assert_eq!(row.get::<i32, _>("attempt_count"), 1);

    let err_reason: Option<String> = sqlx::query_scalar(
        "SELECT error_reason FROM webhook_delivery_attempts WHERE delivery_id = $1",
    )
    .bind(claimed[0].id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(err_reason.as_deref(), Some("FAILED_SSRF"));

    let dlq_count: i32 = sqlx::query_scalar(
        "SELECT consecutive_dlq_count FROM webhook_endpoints WHERE id = $1",
    )
    .bind(ep_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(dlq_count, 1);
}

#[sqlx::test(migrations = "../../migrations")]
async fn circuit_breaker_disables_after_25_dlq_in_24h(pool: PgPool) {
    let org_id = new_org(&pool).await;
    let cipher = test_header_cipher();
    let enc_secret = cipher.encrypt_secret(&generate_secret()).unwrap();

    let ep_id = insert_endpoint(
        &pool,
        org_id,
        "http://127.0.0.1:9/unreachable",
        &enc_secret,
        None,
        None,
    )
    .await;
    sqlx::query(
        "UPDATE webhook_endpoints
         SET consecutive_dlq_count = 24, last_dlq_at = now() - interval '1 hour'
         WHERE id = $1",
    )
    .bind(ep_id)
    .execute(&pool)
    .await
    .unwrap();

    emit_test_event(&pool, org_id).await;
    let claimed = claim_deliveries(&pool, 10).await.unwrap();
    assert_eq!(claimed.len(), 1);
    deliver_one(
        &pool,
        &cipher,
        &SystemResolver,
        &SsrfPolicy::strict(),
        &claimed[0],
    )
    .await
    .unwrap();

    let ep = sqlx::query(
        "SELECT status, consecutive_dlq_count FROM webhook_endpoints WHERE id = $1",
    )
    .bind(ep_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(ep.get::<i32, _>("consecutive_dlq_count"), 25);
    assert_eq!(ep.get::<String, _>("status"), "auto_disabled");
}

#[sqlx::test(migrations = "../../migrations")]
async fn concurrent_claims_never_double_deliver(pool: PgPool) {
    let org_id = new_org(&pool).await;
    let cipher = test_header_cipher();
    let enc_secret = cipher.encrypt_secret(&generate_secret()).unwrap();

    insert_endpoint(
        &pool,
        org_id,
        "https://hooks.example.com/hook",
        &enc_secret,
        None,
        None,
    )
    .await;
    for _ in 0..5 {
        emit_test_event(&pool, org_id).await;
    }

    let (r1, r2) = tokio::join!(claim_deliveries(&pool, 5), claim_deliveries(&pool, 5));
    let c1 = r1.unwrap();
    let c2 = r2.unwrap();
    let ids1: HashSet<Uuid> = c1.iter().map(|d| d.id).collect();
    let ids2: HashSet<Uuid> = c2.iter().map(|d| d.id).collect();

    assert_eq!(ids1.len() + ids2.len(), 5);
    assert!(ids1.is_disjoint(&ids2));
}

#[sqlx::test(migrations = "../../migrations")]
async fn expired_lease_is_reclaimed(pool: PgPool) {
    let org_id = new_org(&pool).await;
    let cipher = test_header_cipher();
    let enc_secret = cipher.encrypt_secret(&generate_secret()).unwrap();

    let ep_id = insert_endpoint(
        &pool,
        org_id,
        "https://hooks.example.com/hook",
        &enc_secret,
        None,
        None,
    )
    .await;
    emit_test_event(&pool, org_id).await;
    emit_test_event(&pool, org_id).await;

    let ids: Vec<Uuid> = sqlx::query_scalar(
        "SELECT id FROM webhook_deliveries WHERE endpoint_id = $1 ORDER BY created_at",
    )
    .bind(ep_id)
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(ids.len(), 2);

    sqlx::query(
        "UPDATE webhook_deliveries
         SET status = 'processing', locked_until = now() - interval '5 seconds'
         WHERE id = $1",
    )
    .bind(ids[0])
    .execute(&pool)
    .await
    .unwrap();

    sqlx::query(
        "UPDATE webhook_deliveries
         SET status = 'processing', locked_until = now() + interval '30 seconds'
         WHERE id = $1",
    )
    .bind(ids[1])
    .execute(&pool)
    .await
    .unwrap();

    let reclaimed = reclaim_expired_leases(&pool).await.unwrap();
    assert_eq!(reclaimed, 1);

    let r0 = sqlx::query("SELECT status, locked_until FROM webhook_deliveries WHERE id = $1")
        .bind(ids[0])
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(r0.get::<String, _>("status"), "retrying");
    assert!(r0
        .get::<Option<sqlx::types::chrono::DateTime<sqlx::types::chrono::Utc>>, _>("locked_until")
        .is_none());

    let r1: String = sqlx::query_scalar("SELECT status FROM webhook_deliveries WHERE id = $1")
        .bind(ids[1])
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(r1, "processing");
}
