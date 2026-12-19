use std::future::Future;
use std::sync::Arc;
use std::time::{Duration, Instant};

use reqwest::header::{CONTENT_TYPE, HeaderMap};
use serde_json::{json, Map, Value};
use sqlx::types::chrono::{DateTime, Utc};
use sqlx::{PgPool, Postgres, Transaction};
use tokio::sync::Semaphore;
use tokio::task::JoinHandle;
use url::Host;
use uuid::Uuid;

use crate::backoff;
use crate::crypto::HeaderCipher;
use crate::db::with_worker;
use crate::ssrf::{self, Resolver, SsrfError, SsrfPolicy};
use crate::webhook_crypto;

pub const DELIVERY_TIMEOUT: Duration = Duration::from_secs(10);
pub const MAX_RESPONSE_PREVIEW_BYTES: usize = 64 * 1024;
pub const CIRCUIT_BREAKER_THRESHOLD: i32 = 25;

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct ClaimedDelivery {
    pub id: Uuid,
    pub organization_id: Uuid,
    pub event_id: Uuid,
    pub endpoint_id: Uuid,
    pub attempt_count: i32,
    pub event_type: String,
    pub payload: Value,
    pub url: String,
    pub secret_encrypted: Vec<u8>,
    pub previous_secret_encrypted: Option<Vec<u8>>,
    pub secret_grace_until: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Copy)]
pub struct WebhookWorkerConfig {
    pub tick: Duration,
    pub concurrency: usize,
}

impl Default for WebhookWorkerConfig {
    fn default() -> Self {
        Self {
            tick: Duration::from_secs(5),
            concurrency: 20,
        }
    }
}

/// Atomically claims up to `limit` pending/retrying deliveries ready for dispatch.
pub async fn claim_deliveries(
    pool: &PgPool,
    limit: i64,
) -> Result<Vec<ClaimedDelivery>, sqlx::Error> {
    if limit <= 0 {
        return Ok(Vec::new());
    }

    let mut tx = with_worker(pool).await?;

    let rows: Vec<ClaimedDelivery> = sqlx::query_as(
        "SELECT d.id, d.organization_id, d.event_id, d.endpoint_id, d.attempt_count,
                ev.type AS event_type, ev.payload,
                ep.url, ep.secret_encrypted, ep.previous_secret_encrypted, ep.secret_grace_until
         FROM webhook_deliveries d
         JOIN webhook_events ev ON ev.id = d.event_id
         JOIN webhook_endpoints ep ON ep.id = d.endpoint_id
         WHERE d.status IN ('pending', 'retrying')
           AND d.next_attempt_at <= now()
           AND ep.status = 'active'
         ORDER BY d.next_attempt_at
         FOR UPDATE OF d SKIP LOCKED
         LIMIT $1",
    )
    .bind(limit)
    .fetch_all(&mut *tx)
    .await?;

    if !rows.is_empty() {
        let ids: Vec<Uuid> = rows.iter().map(|r| r.id).collect();
        sqlx::query(
            "UPDATE webhook_deliveries
             SET status = 'processing',
                 locked_until = now() + interval '60 seconds',
                 updated_at = now()
             WHERE id = ANY($1)",
        )
        .bind(&ids)
        .execute(&mut *tx)
        .await?;
    }

    tx.commit().await?;
    Ok(rows)
}

/// Resets `processing` deliveries whose lease has expired back to `retrying`.
pub async fn reclaim_expired_leases(pool: &PgPool) -> Result<u64, sqlx::Error> {
    let mut tx = with_worker(pool).await?;
    let res = sqlx::query(
        "UPDATE webhook_deliveries
         SET status = 'retrying',
             locked_until = NULL,
             updated_at = now()
         WHERE status = 'processing'
           AND locked_until < now()",
    )
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(res.rows_affected())
}

struct AttemptRecord {
    request_headers: Value,
    response_status: Option<i32>,
    response_headers: Option<Value>,
    response_body_preview: Option<String>,
    latency_ms: Option<i32>,
    error_reason: Option<String>,
}

async fn insert_attempt(
    tx: &mut Transaction<'_, Postgres>,
    d: &ClaimedDelivery,
    attempt_number: i32,
    rec: &AttemptRecord,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO webhook_delivery_attempts (
            organization_id, delivery_id, attempt_number,
            request_headers, response_status, response_headers,
            response_body_preview, latency_ms, error_reason
         )
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)",
    )
    .bind(d.organization_id)
    .bind(d.id)
    .bind(attempt_number)
    .bind(&rec.request_headers)
    .bind(rec.response_status)
    .bind(&rec.response_headers)
    .bind(rec.response_body_preview.as_deref())
    .bind(rec.latency_ms)
    .bind(rec.error_reason.as_deref())
    .execute(&mut **tx)
    .await?;
    Ok(())
}

async fn bump_circuit_breaker(
    tx: &mut Transaction<'_, Postgres>,
    endpoint_id: Uuid,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE webhook_endpoints
         SET consecutive_dlq_count = CASE
                 WHEN last_dlq_at IS NULL OR last_dlq_at < now() - interval '24 hours' THEN 1
                 ELSE consecutive_dlq_count + 1
             END,
             last_dlq_at = now(),
             status = CASE
                 WHEN (CASE
                         WHEN last_dlq_at IS NULL OR last_dlq_at < now() - interval '24 hours' THEN 1
                         ELSE consecutive_dlq_count + 1
                       END) >= $2
                 THEN 'auto_disabled'
                 ELSE status
             END,
             updated_at = now()
         WHERE id = $1",
    )
    .bind(endpoint_id)
    .bind(CIRCUIT_BREAKER_THRESHOLD)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

async fn mark_dead_letter(
    pool: &PgPool,
    d: &ClaimedDelivery,
    next_attempt: i32,
    rec: &AttemptRecord,
) -> Result<(), sqlx::Error> {
    let mut tx = with_worker(pool).await?;
    insert_attempt(&mut tx, d, next_attempt, rec).await?;
    sqlx::query(
        "UPDATE webhook_deliveries
         SET status = 'dead_letter',
             attempt_count = $2,
             locked_until = NULL,
             last_http_status = $3,
             last_latency_ms = $4,
             updated_at = now()
         WHERE id = $1",
    )
    .bind(d.id)
    .bind(next_attempt)
    .bind(rec.response_status)
    .bind(rec.latency_ms)
    .execute(&mut *tx)
    .await?;
    bump_circuit_breaker(&mut tx, d.endpoint_id).await?;
    tx.commit().await?;
    Ok(())
}

async fn mark_failure_with_backoff(
    pool: &PgPool,
    d: &ClaimedDelivery,
    next_attempt: i32,
    rec: &AttemptRecord,
) -> Result<(), sqlx::Error> {
    let attempt_u32 = u32::try_from(next_attempt).unwrap_or(u32::MAX);
    match backoff::next_delay_random(attempt_u32) {
        Some(delay) => {
            let mut tx = with_worker(pool).await?;
            insert_attempt(&mut tx, d, next_attempt, rec).await?;
            sqlx::query(
                "UPDATE webhook_deliveries
                 SET status = 'retrying',
                     attempt_count = $2,
                     next_attempt_at = now() + ($3 * interval '1 second'),
                     locked_until = NULL,
                     last_http_status = $4,
                     last_latency_ms = $5,
                     updated_at = now()
                 WHERE id = $1",
            )
            .bind(d.id)
            .bind(next_attempt)
            .bind(delay.as_secs_f64())
            .bind(rec.response_status)
            .bind(rec.latency_ms)
            .execute(&mut *tx)
            .await?;
            tx.commit().await?;
            Ok(())
        }
        None => mark_dead_letter(pool, d, next_attempt, rec).await,
    }
}

fn headers_to_json(headers: &HeaderMap) -> Value {
    let mut map = Map::new();
    for (name, val) in headers.iter() {
        let value_str = match val.to_str() {
            Ok(s) => s.to_string(),
            Err(_) => String::from_utf8_lossy(val.as_bytes()).into_owned(),
        };
        map.insert(name.as_str().to_string(), Value::String(value_str));
    }
    Value::Object(map)
}

async fn read_body_preview(resp: &mut reqwest::Response) -> Result<String, reqwest::Error> {
    let mut buf = Vec::new();
    while buf.len() < MAX_RESPONSE_PREVIEW_BYTES {
        match resp.chunk().await? {
            Some(chunk) => {
                let remaining = MAX_RESPONSE_PREVIEW_BYTES - buf.len();
                if chunk.len() >= remaining {
                    buf.extend_from_slice(&chunk[..remaining]);
                    break;
                }
                buf.extend_from_slice(&chunk);
            }
            None => break,
        }
    }
    Ok(String::from_utf8_lossy(&buf).into_owned())
}

/// Delivers a single claimed webhook, records the attempt, and updates delivery & circuit breaker state.
pub async fn deliver_one<R: Resolver>(
    pool: &PgPool,
    cipher: &HeaderCipher,
    resolver: &R,
    policy: &SsrfPolicy,
    d: &ClaimedDelivery,
) -> Result<(), sqlx::Error> {
    let next_attempt = d.attempt_count + 1;

    let primary_secret = match cipher.decrypt_secret(&d.secret_encrypted) {
        Ok(s) => s,
        Err(e) => {
            let rec = AttemptRecord {
                request_headers: json!({}),
                response_status: None,
                response_headers: None,
                response_body_preview: None,
                latency_ms: None,
                error_reason: Some(format!("FAILED_DECRYPT: {e}")),
            };
            return mark_dead_letter(pool, d, next_attempt, &rec).await;
        }
    };

    let previous_secret = match (&d.previous_secret_encrypted, d.secret_grace_until) {
        (Some(blob), Some(grace_until)) if grace_until > Utc::now() => {
            match cipher.decrypt_secret(blob) {
                Ok(s) => Some(s),
                Err(e) => {
                    tracing::warn!(endpoint_id = %d.endpoint_id, error = %e, "failed to decrypt previous webhook secret");
                    None
                }
            }
        }
        _ => None,
    };

    let url = match ssrf::parse_target(&d.url) {
        Ok(u) => u,
        Err(_) => {
            let rec = AttemptRecord {
                request_headers: json!({}),
                response_status: None,
                response_headers: None,
                response_body_preview: None,
                latency_ms: None,
                error_reason: Some("FAILED_SSRF".to_string()),
            };
            return mark_dead_letter(pool, d, next_attempt, &rec).await;
        }
    };

    let addr = match ssrf::resolve_checked(resolver, &url, policy).await {
        Ok(a) => a,
        Err(SsrfError::BlockedAddress(_)) => {
            let rec = AttemptRecord {
                request_headers: json!({}),
                response_status: None,
                response_headers: None,
                response_body_preview: None,
                latency_ms: None,
                error_reason: Some("FAILED_SSRF".to_string()),
            };
            return mark_dead_letter(pool, d, next_attempt, &rec).await;
        }
        Err(e) => {
            let rec = AttemptRecord {
                request_headers: json!({}),
                response_status: None,
                response_headers: None,
                response_body_preview: None,
                latency_ms: None,
                error_reason: Some(e.to_string()),
            };
            return mark_failure_with_backoff(pool, d, next_attempt, &rec).await;
        }
    };

    let timestamp = Utc::now().timestamp();
    let body_bytes = serde_json::to_vec(&d.payload).unwrap_or_default();
    let sig_header = webhook_crypto::build_signature_header(
        timestamp,
        &primary_secret,
        previous_secret.as_deref(),
        &body_bytes,
    );
    let delivery_id_str = d.id.to_string();
    let ts_str = timestamp.to_string();

    let masked_req_headers = json!({
        "content-type": "application/json",
        "x-relaypulse-delivery-id": delivery_id_str,
        "x-relaypulse-event": d.event_type,
        "x-relaypulse-timestamp": ts_str,
        "x-relaypulse-signature": "[REDACTED]",
    });

    let mut client_builder = reqwest::Client::builder()
        .use_preconfigured_tls((*crate::tls_check::shared_tls_config()).clone())
        .redirect(reqwest::redirect::Policy::none())
        .timeout(DELIVERY_TIMEOUT);

    if let Some(Host::Domain(domain)) = url.host() {
        client_builder = client_builder.resolve(domain, addr);
    }

    let client = match client_builder.build() {
        Ok(c) => c,
        Err(e) => {
            let rec = AttemptRecord {
                request_headers: masked_req_headers,
                response_status: None,
                response_headers: None,
                response_body_preview: None,
                latency_ms: None,
                error_reason: Some(format!("HTTP client build error: {e}")),
            };
            return mark_failure_with_backoff(pool, d, next_attempt, &rec).await;
        }
    };

    let start = Instant::now();
    let send_res = client
        .post(url)
        .header(CONTENT_TYPE, "application/json")
        .header("X-RelayPulse-Delivery-Id", &delivery_id_str)
        .header("X-RelayPulse-Event", &d.event_type)
        .header("X-RelayPulse-Timestamp", &ts_str)
        .header("X-RelayPulse-Signature", &sig_header)
        .body(body_bytes)
        .send()
        .await;

    let mut resp = match send_res {
        Ok(r) => r,
        Err(e) => {
            let latency_ms = i32::try_from(start.elapsed().as_millis()).unwrap_or(i32::MAX);
            let rec = AttemptRecord {
                request_headers: masked_req_headers,
                response_status: None,
                response_headers: None,
                response_body_preview: None,
                latency_ms: Some(latency_ms),
                error_reason: Some(e.to_string()),
            };
            return mark_failure_with_backoff(pool, d, next_attempt, &rec).await;
        }
    };

    let status = i32::from(resp.status().as_u16());
    let resp_headers = headers_to_json(resp.headers());
    let body_res = read_body_preview(&mut resp).await;
    let latency_ms = i32::try_from(start.elapsed().as_millis()).unwrap_or(i32::MAX);

    let (body_preview, body_err) = match body_res {
        Ok(preview) => (Some(preview), None),
        Err(e) => (None, Some(e.to_string())),
    };

    if (200..300).contains(&status) && body_err.is_none() {
        let rec = AttemptRecord {
            request_headers: masked_req_headers,
            response_status: Some(status),
            response_headers: Some(resp_headers),
            response_body_preview: body_preview,
            latency_ms: Some(latency_ms),
            error_reason: None,
        };
        let mut tx = with_worker(pool).await?;
        insert_attempt(&mut tx, d, next_attempt, &rec).await?;
        sqlx::query(
            "UPDATE webhook_deliveries
             SET status = 'delivered',
                 attempt_count = $2,
                 locked_until = NULL,
                 last_http_status = $3,
                 last_latency_ms = $4,
                 updated_at = now()
             WHERE id = $1",
        )
        .bind(d.id)
        .bind(next_attempt)
        .bind(status)
        .bind(latency_ms)
        .execute(&mut *tx)
        .await?;
        sqlx::query(
            "UPDATE webhook_endpoints
             SET consecutive_dlq_count = 0,
                 updated_at = now()
             WHERE id = $1",
        )
        .bind(d.endpoint_id)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(())
    } else {
        let error_reason = body_err.unwrap_or_else(|| format!("HTTP {status}"));
        let rec = AttemptRecord {
            request_headers: masked_req_headers,
            response_status: Some(status),
            response_headers: Some(resp_headers),
            response_body_preview: body_preview,
            latency_ms: Some(latency_ms),
            error_reason: Some(error_reason),
        };
        mark_failure_with_backoff(pool, d, next_attempt, &rec).await
    }
}

pub async fn webhook_tick<R: Resolver + Clone + Send + Sync + 'static>(
    pool: PgPool,
    cipher: Arc<HeaderCipher>,
    resolver: R,
    policy: SsrfPolicy,
    sem: Arc<Semaphore>,
) -> Vec<JoinHandle<()>> {
    if let Err(e) = reclaim_expired_leases(&pool).await {
        tracing::error!(error = %e, "failed to reclaim expired webhook leases");
    }

    let avail = sem.available_permits();
    if avail == 0 {
        return Vec::new();
    }

    let limit = i64::try_from(avail).unwrap_or(i64::MAX);
    let claimed = match claim_deliveries(&pool, limit).await {
        Ok(list) => list,
        Err(e) => {
            tracing::error!(error = %e, "failed to claim webhook deliveries");
            return Vec::new();
        }
    };

    let mut handles = Vec::with_capacity(claimed.len());
    for d in claimed {
        let permit = match sem.clone().acquire_owned().await {
            Ok(p) => p,
            Err(_) => break,
        };
        let pool = pool.clone();
        let cipher = cipher.clone();
        let resolver = resolver.clone();
        let handle = tokio::spawn(async move {
            let _permit = permit;
            if let Err(e) = deliver_one(&pool, &cipher, &resolver, &policy, &d).await {
                tracing::error!(delivery_id = %d.id, error = %e, "failed to deliver webhook");
            }
        });
        handles.push(handle);
    }

    handles
}

pub async fn run_webhook_worker<R, F>(
    pool: PgPool,
    cipher: Arc<HeaderCipher>,
    resolver: R,
    policy: SsrfPolicy,
    config: WebhookWorkerConfig,
    shutdown: F,
) where
    R: Resolver + Clone + Send + Sync + 'static,
    F: Future<Output = ()> + Send,
{
    let sem = Arc::new(Semaphore::new(config.concurrency.max(1)));
    let mut interval = tokio::time::interval(config.tick);
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut in_flight = tokio::task::JoinSet::new();
    tokio::pin!(shutdown);

    loop {
        tokio::select! {
            _ = &mut shutdown => {
                break;
            }
            Some(_) = in_flight.join_next(), if !in_flight.is_empty() => {}
            _ = interval.tick() => {
                while in_flight.try_join_next().is_some() {}
                let handles = webhook_tick(
                    pool.clone(),
                    cipher.clone(),
                    resolver.clone(),
                    policy,
                    sem.clone(),
                ).await;
                for handle in handles {
                    in_flight.spawn(async move {
                        let _ = handle.await;
                    });
                }
            }
        }
    }

    if !in_flight.is_empty() {
        let count = in_flight.len();
        tracing::info!(in_flight = count, "draining in-flight webhook deliveries");
        let drain = async {
            while in_flight.join_next().await.is_some() {}
        };
        if tokio::time::timeout(Duration::from_secs(15), drain).await.is_err() {
            tracing::warn!(remaining = in_flight.len(), "timed out draining webhook deliveries");
            in_flight.abort_all();
        }
    }
}
