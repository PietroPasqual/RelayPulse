use std::str::FromStr;

use serde::Serialize;
use sqlx::{PgConnection, Row};
use uuid::Uuid;

use crate::ApiError;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MetricsWindow {
    H24,
    D7,
    D30,
    D90,
}

impl MetricsWindow {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::H24 => "24h",
            Self::D7 => "7d",
            Self::D30 => "30d",
            Self::D90 => "90d",
        }
    }

    fn pg_interval(self) -> &'static str {
        match self {
            Self::H24 => "24 hours",
            Self::D7 => "7 days",
            Self::D30 => "30 days",
            Self::D90 => "90 days",
        }
    }

    fn bucket_unit(self) -> &'static str {
        match self {
            Self::H24 => "hour",
            Self::D7 | Self::D30 | Self::D90 => "day",
        }
    }
}

impl FromStr for MetricsWindow {
    type Err = ApiError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "24h" => Ok(Self::H24),
            "7d" => Ok(Self::D7),
            "30d" => Ok(Self::D30),
            "90d" => Ok(Self::D90),
            _ => Err(ApiError::BadRequest(
                "window must be one of: 24h, 7d, 30d, 90d".to_string(),
            )),
        }
    }
}

#[derive(Debug, Serialize)]
pub struct MetricsBucket {
    pub bucket: String,
    pub total_checks: i64,
    pub successful_checks: i64,
    pub uptime_pct: Option<f64>,
    pub avg_latency_ms: Option<f64>,
    pub p95_latency_ms: Option<f64>,
}

#[derive(Debug, Serialize)]
pub struct MonitorMetrics {
    pub monitor_id: Uuid,
    pub window: String,
    pub total_checks: i64,
    pub successful_checks: i64,
    pub uptime_pct: Option<f64>,
    pub avg_latency_ms: Option<f64>,
    pub p50_latency_ms: Option<f64>,
    pub p95_latency_ms: Option<f64>,
    pub p99_latency_ms: Option<f64>,
    pub series: Vec<MetricsBucket>,
}

fn compute_uptime(total_checks: i64, successful_checks: i64) -> Option<f64> {
    if total_checks == 0 {
        None
    } else {
        Some((successful_checks as f64 / total_checks as f64) * 100.0)
    }
}

pub async fn query_monitor_metrics(
    conn: &mut PgConnection,
    org_id: Uuid,
    monitor_id: Uuid,
    window: MetricsWindow,
) -> Result<MonitorMetrics, sqlx::Error> {
    match window {
        MetricsWindow::H24 | MetricsWindow::D7 | MetricsWindow::D30 => {
            query_raw_metrics(conn, org_id, monitor_id, window).await
        }
        MetricsWindow::D90 => query_rollup_metrics(conn, org_id, monitor_id).await,
    }
}

async fn query_raw_metrics(
    conn: &mut PgConnection,
    org_id: Uuid,
    monitor_id: Uuid,
    window: MetricsWindow,
) -> Result<MonitorMetrics, sqlx::Error> {
    let interval = window.pg_interval();
    let unit = window.bucket_unit();

    let summary_row = sqlx::query(
        "SELECT \
            COUNT(*) FILTER (WHERE status <> 'blocked_ssrf')::bigint AS total_checks, \
            COUNT(*) FILTER (WHERE status IN ('up', 'degraded'))::bigint AS successful_checks, \
            AVG(latency_ms) FILTER (WHERE status <> 'blocked_ssrf' AND latency_ms IS NOT NULL)::float8 AS avg_latency_ms, \
            percentile_cont(ARRAY[0.5, 0.95, 0.99]::float8[]) WITHIN GROUP (ORDER BY latency_ms) \
                FILTER (WHERE status <> 'blocked_ssrf' AND latency_ms IS NOT NULL) AS percentiles \
         FROM check_results \
         WHERE organization_id = $1 \
           AND monitor_id = $2 \
           AND checked_at >= now() - $3::interval",
    )
    .bind(org_id)
    .bind(monitor_id)
    .bind(interval)
    .fetch_one(&mut *conn)
    .await?;

    let total_checks: i64 = summary_row.get("total_checks");
    let successful_checks: i64 = summary_row.get("successful_checks");
    let avg_latency_ms: Option<f64> = summary_row.get("avg_latency_ms");
    let percentiles: Option<Vec<f64>> = summary_row.get("percentiles");
    let (p50_latency_ms, p95_latency_ms, p99_latency_ms) = match percentiles {
        Some(p) if p.len() == 3 => (Some(p[0]), Some(p[1]), Some(p[2])),
        _ => (None, None, None),
    };

    let series_rows = sqlx::query(
        "SELECT \
            to_char(date_trunc($4, checked_at) AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"') AS bucket, \
            COUNT(*)::bigint AS total_checks, \
            COUNT(*) FILTER (WHERE status IN ('up', 'degraded'))::bigint AS successful_checks, \
            AVG(latency_ms) FILTER (WHERE latency_ms IS NOT NULL)::float8 AS avg_latency_ms, \
            percentile_cont(0.95) WITHIN GROUP (ORDER BY latency_ms) \
                FILTER (WHERE latency_ms IS NOT NULL)::float8 AS p95_latency_ms \
         FROM check_results \
         WHERE organization_id = $1 \
           AND monitor_id = $2 \
           AND checked_at >= now() - $3::interval \
           AND status <> 'blocked_ssrf' \
         GROUP BY date_trunc($4, checked_at) \
         ORDER BY date_trunc($4, checked_at) ASC",
    )
    .bind(org_id)
    .bind(monitor_id)
    .bind(interval)
    .bind(unit)
    .fetch_all(&mut *conn)
    .await?;

    let series = series_rows
        .into_iter()
        .map(|r| {
            let total: i64 = r.get("total_checks");
            let succ: i64 = r.get("successful_checks");
            MetricsBucket {
                bucket: r.get("bucket"),
                total_checks: total,
                successful_checks: succ,
                uptime_pct: compute_uptime(total, succ),
                avg_latency_ms: r.get("avg_latency_ms"),
                p95_latency_ms: r.get("p95_latency_ms"),
            }
        })
        .collect();

    Ok(MonitorMetrics {
        monitor_id,
        window: window.as_str().to_string(),
        total_checks,
        successful_checks,
        uptime_pct: compute_uptime(total_checks, successful_checks),
        avg_latency_ms,
        p50_latency_ms,
        p95_latency_ms,
        p99_latency_ms,
        series,
    })
}

async fn query_rollup_metrics(
    conn: &mut PgConnection,
    org_id: Uuid,
    monitor_id: Uuid,
) -> Result<MonitorMetrics, sqlx::Error> {
    let rows = sqlx::query(
        "WITH today_utc AS ( \
            SELECT (now() AT TIME ZONE 'UTC')::date AS d \
         ), \
         rollup_days AS ( \
            SELECT \
                day, \
                total_checks::bigint AS total_checks, \
                successful_checks::bigint AS successful_checks, \
                avg_latency_ms::float8 AS avg_latency_ms, \
                p95_latency_ms::float8 AS p95_latency_ms \
            FROM monitor_daily_rollups, today_utc \
            WHERE organization_id = $1 \
              AND monitor_id = $2 \
              AND day >= today_utc.d - 89 \
         ), \
         today_live AS ( \
            SELECT \
                today_utc.d AS day, \
                COUNT(*) FILTER (WHERE status <> 'blocked_ssrf')::bigint AS total_checks, \
                COUNT(*) FILTER (WHERE status IN ('up', 'degraded'))::bigint AS successful_checks, \
                AVG(latency_ms) FILTER (WHERE status <> 'blocked_ssrf' AND latency_ms IS NOT NULL)::float8 AS avg_latency_ms, \
                percentile_cont(0.95) WITHIN GROUP (ORDER BY latency_ms) \
                    FILTER (WHERE status <> 'blocked_ssrf' AND latency_ms IS NOT NULL)::float8 AS p95_latency_ms \
            FROM check_results, today_utc \
            WHERE organization_id = $1 \
              AND monitor_id = $2 \
              AND checked_at >= (today_utc.d::timestamp AT TIME ZONE 'UTC') \
              AND checked_at < ((today_utc.d + 1)::timestamp AT TIME ZONE 'UTC') \
              AND NOT EXISTS (SELECT 1 FROM rollup_days r WHERE r.day = today_utc.d) \
            GROUP BY today_utc.d \
            HAVING COUNT(*) FILTER (WHERE status <> 'blocked_ssrf') > 0 \
         ), \
         combined AS ( \
            SELECT * FROM rollup_days \
            UNION ALL \
            SELECT * FROM today_live \
         ) \
         SELECT \
            to_char(day::timestamp, 'YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"') AS bucket, \
            total_checks, \
            successful_checks, \
            avg_latency_ms, \
            p95_latency_ms \
         FROM combined \
         ORDER BY day ASC",
    )
    .bind(org_id)
    .bind(monitor_id)
    .fetch_all(&mut *conn)
    .await?;

    let mut total_checks: i64 = 0;
    let mut successful_checks: i64 = 0;
    let mut avg_weighted_sum: f64 = 0.0;
    let mut avg_weight: i64 = 0;
    let mut p95_weighted_sum: f64 = 0.0;
    let mut p95_weight: i64 = 0;

    let mut series = Vec::with_capacity(rows.len());
    for r in rows {
        let total: i64 = r.get("total_checks");
        let succ: i64 = r.get("successful_checks");
        let avg: Option<f64> = r.get("avg_latency_ms");
        let p95: Option<f64> = r.get("p95_latency_ms");

        total_checks += total;
        successful_checks += succ;
        if let Some(a) = avg {
            if total > 0 {
                avg_weighted_sum += a * (total as f64);
                avg_weight += total;
            }
        }
        if let Some(p) = p95 {
            if total > 0 {
                p95_weighted_sum += p * (total as f64);
                p95_weight += total;
            }
        }

        series.push(MetricsBucket {
            bucket: r.get("bucket"),
            total_checks: total,
            successful_checks: succ,
            uptime_pct: compute_uptime(total, succ),
            avg_latency_ms: avg,
            p95_latency_ms: p95,
        });
    }

    let avg_latency_ms = (avg_weight > 0).then(|| avg_weighted_sum / (avg_weight as f64));
    let p95_latency_ms = (p95_weight > 0).then(|| p95_weighted_sum / (p95_weight as f64));

    Ok(MonitorMetrics {
        monitor_id,
        window: MetricsWindow::D90.as_str().to_string(),
        total_checks,
        successful_checks,
        uptime_pct: compute_uptime(total_checks, successful_checks),
        avg_latency_ms,
        p50_latency_ms: None,
        p95_latency_ms,
        p99_latency_ms: None,
        series,
    })
}
