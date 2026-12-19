use std::future::Future;
use std::time::Duration;

use sqlx::types::chrono::{NaiveDate, Utc};
use sqlx::PgPool;

use crate::db;

/// Aggregates all non-SSRF-blocked `check_results` for the given UTC calendar `day`
/// into `monitor_daily_rollups`. Idempotent via `ON CONFLICT (monitor_id, day) DO UPDATE`.
pub async fn aggregate_day(pool: &PgPool, day: NaiveDate) -> Result<u64, sqlx::Error> {
    let mut tx = db::with_worker(pool).await?;

    let result = sqlx::query(
        "INSERT INTO monitor_daily_rollups (
             monitor_id,
             organization_id,
             day,
             total_checks,
             successful_checks,
             avg_latency_ms,
             p95_latency_ms,
             downtime_seconds
         )
         SELECT
             cr.monitor_id,
             cr.organization_id,
             $1::date AS day,
             COUNT(*)::int AS total_checks,
             COUNT(*) FILTER (WHERE cr.status IN ('up', 'degraded'))::int AS successful_checks,
             ROUND(AVG(cr.latency_ms) FILTER (WHERE cr.latency_ms IS NOT NULL))::int AS avg_latency_ms,
             ROUND(
                 (percentile_cont(0.95) WITHIN GROUP (ORDER BY cr.latency_ms)
                     FILTER (WHERE cr.latency_ms IS NOT NULL))::numeric
             )::int AS p95_latency_ms,
             COALESCE(SUM(m.interval_sec) FILTER (WHERE cr.status = 'fail'), 0)::int AS downtime_seconds
         FROM check_results cr
         JOIN monitors m ON m.id = cr.monitor_id
         WHERE cr.checked_at >= ($1::date AT TIME ZONE 'UTC')
           AND cr.checked_at < (($1::date + 1) AT TIME ZONE 'UTC')
           AND cr.status <> 'blocked_ssrf'
         GROUP BY cr.monitor_id, cr.organization_id
         ON CONFLICT (monitor_id, day) DO UPDATE SET
             total_checks = EXCLUDED.total_checks,
             successful_checks = EXCLUDED.successful_checks,
             avg_latency_ms = EXCLUDED.avg_latency_ms,
             p95_latency_ms = EXCLUDED.p95_latency_ms,
             downtime_seconds = EXCLUDED.downtime_seconds",
    )
    .bind(day)
    .execute(&mut *tx)
    .await?;

    tx.commit().await?;
    Ok(result.rows_affected())
}

const PURGE_BATCH_SIZE: i64 = 5_000;

/// Deletes raw `check_results` older than `retention_days` in bounded batches to avoid long locks.
pub async fn purge_expired_checks(pool: &PgPool, retention_days: i32) -> Result<u64, sqlx::Error> {
    let mut total = 0u64;
    loop {
        let mut tx = db::with_worker(pool).await?;
        let result = sqlx::query(
            "DELETE FROM check_results
             WHERE id IN (
                 SELECT id FROM check_results
                 WHERE checked_at < now() - make_interval(days => $1)
                 LIMIT $2
             )",
        )
        .bind(retention_days)
        .bind(PURGE_BATCH_SIZE)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        let deleted = result.rows_affected();
        total += deleted;
        if deleted < PURGE_BATCH_SIZE as u64 {
            break;
        }
    }
    Ok(total)
}

/// Deletes expired `idempotency_keys` (`expires_at <= now()`) in bounded batches.
pub async fn purge_expired_idempotency_keys(pool: &PgPool) -> Result<u64, sqlx::Error> {
    let mut total = 0u64;
    loop {
        let mut tx = db::with_worker(pool).await?;
        let result = sqlx::query(
            "DELETE FROM idempotency_keys
             WHERE ctid IN (
                 SELECT ctid FROM idempotency_keys
                 WHERE expires_at <= now()
                 LIMIT $1
             )",
        )
        .bind(PURGE_BATCH_SIZE)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        let deleted = result.rows_affected();
        total += deleted;
        if deleted < PURGE_BATCH_SIZE as u64 {
            break;
        }
    }
    Ok(total)
}

/// Deletes finalized `webhook_deliveries` (`delivered`/`dead_letter`, cascading to
/// `webhook_delivery_attempts`) and orphaned `webhook_events` older than `retention_days`
/// in bounded batches.
pub async fn purge_expired_webhooks(
    pool: &PgPool,
    retention_days: i32,
) -> Result<u64, sqlx::Error> {
    let mut total = 0u64;
    loop {
        let mut tx = db::with_worker(pool).await?;
        let result = sqlx::query(
            "DELETE FROM webhook_deliveries
             WHERE id IN (
                 SELECT id FROM webhook_deliveries
                 WHERE status IN ('delivered', 'dead_letter')
                   AND updated_at < now() - make_interval(days => $1)
                 LIMIT $2
             )",
        )
        .bind(retention_days)
        .bind(PURGE_BATCH_SIZE)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        let deleted = result.rows_affected();
        total += deleted;
        if deleted < PURGE_BATCH_SIZE as u64 {
            break;
        }
    }

    loop {
        let mut tx = db::with_worker(pool).await?;
        let result = sqlx::query(
            "DELETE FROM webhook_events
             WHERE id IN (
                 SELECT we.id FROM webhook_events we
                 WHERE we.created_at < now() - make_interval(days => $1)
                   AND NOT EXISTS (
                       SELECT 1 FROM webhook_deliveries wd WHERE wd.event_id = we.id
                   )
                 LIMIT $2
             )",
        )
        .bind(retention_days)
        .bind(PURGE_BATCH_SIZE)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        let deleted = result.rows_affected();
        total += deleted;
        if deleted < PURGE_BATCH_SIZE as u64 {
            break;
        }
    }

    Ok(total)
}

/// Periodically aggregates yesterday's and today's (UTC) daily rollups and purges expired
/// `check_results`, `idempotency_keys`, and webhook history until `shutdown` resolves.
pub async fn run_rollup_loop<F: Future<Output = ()> + Send>(
    pool: PgPool,
    interval: Duration,
    retention_days: i32,
    shutdown: F,
) {
    let mut ticker = tokio::time::interval(interval);
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    tokio::pin!(shutdown);

    loop {
        tokio::select! {
            _ = &mut shutdown => {
                break;
            }
            _ = ticker.tick() => {
                let today = Utc::now().date_naive();
                if let Some(yesterday) = today.pred_opt() {
                    if let Err(e) = aggregate_day(&pool, yesterday).await {
                        tracing::error!(day = %yesterday, error = %e, "failed to aggregate daily rollup");
                    }
                }
                if let Err(e) = aggregate_day(&pool, today).await {
                    tracing::error!(day = %today, error = %e, "failed to aggregate daily rollup");
                }
                if let Err(e) = purge_expired_checks(&pool, retention_days).await {
                    tracing::error!(retention_days, error = %e, "failed to purge expired check results");
                }
                if let Err(e) = purge_expired_idempotency_keys(&pool).await {
                    tracing::error!(error = %e, "failed to purge expired idempotency keys");
                }
                if let Err(e) = purge_expired_webhooks(&pool, retention_days).await {
                    tracing::error!(retention_days, error = %e, "failed to purge expired webhook records");
                }
            }
        }
    }
}
