use std::str::FromStr;

use sqlx::PgPool;
use uuid::Uuid;

use crate::checker::CheckResult;
use crate::db::with_worker;
use crate::monitor_state::{self, MonitorState, MonitorStatus, Thresholds, Transition};
use crate::transitions;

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
    status: String,
    consecutive_failures: i32,
    consecutive_successes: i32,
    consecutive_degraded: i32,
    failure_threshold: i32,
    recovery_threshold: i32,
    degraded_threshold: i32,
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
        "SELECT organization_id, status,
                consecutive_failures, consecutive_successes, consecutive_degraded,
                failure_threshold, recovery_threshold, degraded_threshold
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
            latency_ms, dns_ms, ttfb_ms, error_code, error_message
         )
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)",
    )
    .bind(monitor_id)
    .bind(row.organization_id)
    .bind(result.outcome.as_str())
    .bind(result.http_status.map(i32::from))
    .bind(result.latency_ms.map(|v| i32::try_from(v).unwrap_or(i32::MAX)))
    .bind(result.dns_ms.map(|v| i32::try_from(v).unwrap_or(i32::MAX)))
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

    transitions::handle_transition(&mut tx, monitor_id, row.organization_id, &transition).await?;

    tx.commit().await?;
    Ok(Some(transition))
}
