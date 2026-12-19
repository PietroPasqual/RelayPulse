use std::collections::BTreeMap;
use std::future::Future;
use std::str::FromStr;
use std::sync::Arc;
use std::time::Duration;

use serde_json::json;
use sqlx::PgPool;
use tokio::sync::Semaphore;
use tokio::task::JoinHandle;
use uuid::Uuid;

use crate::checker::{self, CheckResult, CheckTarget};
use crate::crypto::HeaderCipher;
use crate::db::with_worker;
use crate::monitor_state::{self, MonitorState, MonitorStatus, Outcome, Thresholds, Transition};
use crate::rbac::Env;
use crate::ssrf::{self, Resolver, SsrfPolicy};
use crate::tls_check;
use crate::transitions;
use crate::webhook_events;

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct DueMonitor {
    pub id: Uuid,
    pub organization_id: Uuid,
    pub url: String,
    pub method: String,
    pub headers_encrypted: Option<Vec<u8>>,
    pub body: Option<String>,
    pub timeout_ms: i32,
    pub expected_status_min: i32,
    pub expected_status_max: i32,
    pub expect_body_contains: Option<String>,
    pub expect_json_pointer: Option<String>,
    pub expect_json_value: Option<String>,
    pub degraded_ms: i32,
}

#[derive(sqlx::FromRow)]
struct PersistMonitorRow {
    organization_id: Uuid,
    environment: String,
    name: String,
    url: String,
    status: String,
    consecutive_failures: i32,
    consecutive_successes: i32,
    consecutive_degraded: i32,
    failure_threshold: i32,
    recovery_threshold: i32,
    degraded_threshold: i32,
    last_cert_alert_days: Option<i32>,
}

/// Atomically claims up to `limit` due, unpaused monitors and bumps their `next_check_at`
/// by `interval_sec`.
pub async fn claim_due(pool: &PgPool, limit: i64) -> Result<Vec<DueMonitor>, sqlx::Error> {
    if limit <= 0 {
        return Ok(Vec::new());
    }

    let mut tx = with_worker(pool).await?;

    let monitors: Vec<DueMonitor> = sqlx::query_as(
        "SELECT id, organization_id, url, method, headers_encrypted, body,
                timeout_ms, expected_status_min, expected_status_max,
                expect_body_contains, expect_json_pointer, expect_json_value, degraded_ms
         FROM monitors
         WHERE status <> 'paused' AND next_check_at <= now()
         ORDER BY next_check_at
         FOR UPDATE SKIP LOCKED
         LIMIT $1",
    )
    .bind(limit)
    .fetch_all(&mut *tx)
    .await?;

    if !monitors.is_empty() {
        let ids: Vec<Uuid> = monitors.iter().map(|m| m.id).collect();
        sqlx::query(
            "UPDATE monitors
             SET next_check_at = now() + interval_sec * interval '1 second'
             WHERE id = ANY($1)",
        )
        .bind(&ids)
        .execute(&mut *tx)
        .await?;
    }

    tx.commit().await?;
    Ok(monitors)
}

/// Persists a check result, updates monitor state/counters, and invokes `handle_transition`.
///
/// Returns `Ok(None)` without writing anything if the monitor was deleted or is `paused`.
pub async fn persist_result(
    pool: &PgPool,
    monitor_id: Uuid,
    result: &CheckResult,
) -> Result<Option<Transition>, sqlx::Error> {
    let mut tx = with_worker(pool).await?;

    let row: Option<PersistMonitorRow> = sqlx::query_as(
        "SELECT organization_id, environment, name, url, status,
                consecutive_failures, consecutive_successes, consecutive_degraded,
                failure_threshold, recovery_threshold, degraded_threshold,
                last_cert_alert_days
         FROM monitors
         WHERE id = $1
         FOR UPDATE",
    )
    .bind(monitor_id)
    .fetch_optional(&mut *tx)
    .await?;

    let Some(row) = row else {
        tx.rollback().await?;
        return Ok(None);
    };

    let status = MonitorStatus::from_str(&row.status)
        .map_err(|e| sqlx::Error::Decode(Box::new(e)))?;

    if status == MonitorStatus::Paused {
        tx.rollback().await?;
        return Ok(None);
    }

    let state = MonitorState {
        status,
        consecutive_failures: u32::try_from(row.consecutive_failures).unwrap_or(0),
        consecutive_successes: u32::try_from(row.consecutive_successes).unwrap_or(0),
        consecutive_degraded: u32::try_from(row.consecutive_degraded).unwrap_or(0),
    };
    let thresholds = Thresholds {
        failure: u32::try_from(row.failure_threshold).unwrap_or(1),
        recovery: u32::try_from(row.recovery_threshold).unwrap_or(1),
        degraded: u32::try_from(row.degraded_threshold).unwrap_or(1),
    };

    let (next_state, transition) = monitor_state::apply(&state, result.outcome, &thresholds);

    sqlx::query(
        "INSERT INTO check_results (
            monitor_id, organization_id, status, http_status,
            latency_ms, dns_ms, tls_ms, ttfb_ms, error_code, error_message
         )
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)",
    )
    .bind(monitor_id)
    .bind(row.organization_id)
    .bind(result.outcome.as_str())
    .bind(result.http_status.map(i32::from))
    .bind(result.latency_ms.map(|v| i32::try_from(v).unwrap_or(i32::MAX)))
    .bind(result.dns_ms.map(|v| i32::try_from(v).unwrap_or(i32::MAX)))
    .bind(result.tls_ms.map(|v| i32::try_from(v).unwrap_or(i32::MAX)))
    .bind(result.ttfb_ms.map(|v| i32::try_from(v).unwrap_or(i32::MAX)))
    .bind(result.error_code)
    .bind(result.error_message.as_deref())
    .execute(&mut *tx)
    .await?;

    sqlx::query(
        "UPDATE monitors
         SET status = $2,
             consecutive_failures = $3,
             consecutive_successes = $4,
             consecutive_degraded = $5,
             last_checked_at = now(),
             updated_at = now()
         WHERE id = $1",
    )
    .bind(monitor_id)
    .bind(next_state.status.as_str())
    .bind(i32::try_from(next_state.consecutive_failures).unwrap_or(i32::MAX))
    .bind(i32::try_from(next_state.consecutive_successes).unwrap_or(i32::MAX))
    .bind(i32::try_from(next_state.consecutive_degraded).unwrap_or(i32::MAX))
    .execute(&mut *tx)
    .await?;

    let root_cause = (transition == Transition::OpenedDown)
        .then(|| derive_root_cause(result))
        .flatten();
    transitions::handle_transition(
        &mut tx,
        monitor_id,
        row.organization_id,
        &transition,
        root_cause.as_deref(),
    )
    .await?;

    if let Some(days) = result.cert_days_remaining {
        if let Some(bucket) = tls_check::expiry_bucket(days) {
            if row.last_cert_alert_days.is_none_or(|prev| bucket < prev) {
                let env = Env::from_str(&row.environment)
                    .map_err(|e| sqlx::Error::Decode(Box::new(e)))?;
                webhook_events::emit_event(
                    &mut tx,
                    row.organization_id,
                    env,
                    "cert.expiring",
                    json!({
                        "monitor_id": monitor_id,
                        "monitor_name": row.name,
                        "target_url": row.url,
                        "days_remaining": days,
                        "threshold_days": bucket,
                    }),
                )
                .await?;
                sqlx::query("UPDATE monitors SET last_cert_alert_days = $2 WHERE id = $1")
                    .bind(monitor_id)
                    .bind(bucket)
                    .execute(&mut *tx)
                    .await?;
            }
        } else if days > 14 && row.last_cert_alert_days.is_some() {
            sqlx::query("UPDATE monitors SET last_cert_alert_days = NULL WHERE id = $1")
                .bind(monitor_id)
                .execute(&mut *tx)
                .await?;
        }
    }

    tx.commit().await?;
    Ok(Some(transition))
}

fn derive_root_cause(result: &CheckResult) -> Option<String> {
    if let (Some(code), Some("http_status")) = (result.http_status, result.error_code) {
        return Some(format!("HTTP {code}"));
    }
    result
        .error_message
        .clone()
        .or_else(|| result.error_code.map(str::to_string))
}

#[derive(Debug, Clone, Copy)]
pub struct SchedulerConfig {
    pub tick: Duration,
    pub concurrency: usize,
}

impl Default for SchedulerConfig {
    fn default() -> Self {
        Self {
            tick: Duration::from_secs(10),
            concurrency: 50,
        }
    }
}

fn build_check_target(m: &DueMonitor, cipher: &HeaderCipher) -> Result<CheckTarget, String> {
    let url = ssrf::parse_target(&m.url).map_err(|e| format!("invalid monitor url: {e}"))?;
    let method = reqwest::Method::from_bytes(m.method.as_bytes())
        .map_err(|e| format!("invalid HTTP method: {e}"))?;
    let headers = match &m.headers_encrypted {
        Some(blob) => cipher
            .decrypt(blob)
            .map_err(|e| format!("failed to decrypt headers: {e}"))?,
        None => BTreeMap::new(),
    };
    let timeout_ms = u64::try_from(m.timeout_ms.max(1)).unwrap_or(10_000);
    let min_status = u16::try_from(m.expected_status_min).unwrap_or(200);
    let max_status = u16::try_from(m.expected_status_max).unwrap_or(299);
    let degraded_ms = u32::try_from(m.degraded_ms.max(0)).unwrap_or(1500);

    Ok(CheckTarget {
        url,
        method,
        headers,
        body: m.body.clone(),
        timeout: Duration::from_millis(timeout_ms),
        expected_status: (min_status, max_status),
        expect_body_contains: m.expect_body_contains.clone(),
        expect_json_pointer: m.expect_json_pointer.clone(),
        expect_json_value: m.expect_json_value.clone(),
        degraded_ms,
    })
}

pub async fn tick<R: Resolver + Clone + Send + Sync + 'static>(
    pool: PgPool,
    cipher: Arc<HeaderCipher>,
    resolver: R,
    policy: SsrfPolicy,
    sem: Arc<Semaphore>,
) -> Vec<JoinHandle<()>> {
    let avail = sem.available_permits();
    if avail == 0 {
        return Vec::new();
    }

    let limit = i64::try_from(avail).unwrap_or(i64::MAX);
    let due = match claim_due(&pool, limit).await {
        Ok(list) => list,
        Err(e) => {
            tracing::error!(error = %e, "failed to claim due monitors");
            return Vec::new();
        }
    };

    let mut handles = Vec::with_capacity(due.len());
    for m in due {
        let permit = match sem.clone().acquire_owned().await {
            Ok(p) => p,
            Err(_) => break,
        };
        let pool = pool.clone();
        let cipher = cipher.clone();
        let resolver = resolver.clone();
        let handle = tokio::spawn(async move {
            let _permit = permit;
            let result = match build_check_target(&m, &cipher) {
                Ok(target) => checker::run_check(&target, &resolver, &policy).await,
                Err(msg) => CheckResult {
                    outcome: Outcome::Fail,
                    http_status: None,
                    latency_ms: None,
                    dns_ms: None,
                    tls_ms: None,
                    ttfb_ms: None,
                    cert_days_remaining: None,
                    error_code: Some("config_error"),
                    error_message: Some(msg),
                },
            };
            if let Err(e) = persist_result(&pool, m.id, &result).await {
                tracing::error!(monitor_id = %m.id, error = %e, "failed to persist check result");
            }
        });
        handles.push(handle);
    }

    handles
}

pub async fn run_scheduler<R, F>(
    pool: PgPool,
    cipher: Arc<HeaderCipher>,
    resolver: R,
    policy: SsrfPolicy,
    config: SchedulerConfig,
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
                let handles = tick(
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
        tracing::info!(in_flight = count, "draining in-flight scheduler checks");
        let drain = async {
            while in_flight.join_next().await.is_some() {}
        };
        if tokio::time::timeout(Duration::from_secs(15), drain).await.is_err() {
            tracing::warn!(remaining = in_flight.len(), "timed out draining scheduler checks");
            in_flight.abort_all();
        }
    }
}
