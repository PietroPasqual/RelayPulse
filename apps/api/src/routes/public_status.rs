use std::collections::HashMap;

use axum::{
    extract::{Path, State},
    http::{header, StatusCode},
    response::IntoResponse,
    routing::get,
    Json, Router,
};
use serde::Serialize;
use sqlx::Row;
use uuid::Uuid;

use super::orgs::internal;
use crate::{db::with_public, ApiError, AppState};

const CACHE_CONTROL_HEADER: &str = "public, s-maxage=30, stale-while-revalidate=60";

pub fn router() -> Router<AppState> {
    Router::new().route("/api/v1/public/status/{org_slug}", get(get_public_status))
}

#[derive(Debug, Serialize)]
struct PublicOrganization {
    name: String,
    slug: String,
}

#[derive(Debug, Serialize)]
struct PublicRollupDay {
    day: String,
    total_checks: i32,
    successful_checks: i32,
    uptime_pct: Option<f64>,
    avg_latency_ms: Option<i32>,
    p95_latency_ms: Option<i32>,
    downtime_seconds: i32,
}

#[derive(Debug, Serialize)]
struct PublicMonitor {
    id: Uuid,
    name: String,
    status: String,
    environment: String,
    last_checked_at: Option<String>,
    days: Vec<PublicRollupDay>,
}

#[derive(Debug, Serialize)]
struct PublicIncidentUpdate {
    id: Uuid,
    message: String,
    created_at: String,
}

#[derive(Debug, Serialize)]
struct PublicIncident {
    id: Uuid,
    monitor_id: Uuid,
    status: String,
    severity: String,
    opened_at: String,
    acknowledged_at: Option<String>,
    resolved_at: Option<String>,
    mttr_seconds: Option<i32>,
    root_cause: Option<String>,
    updates: Vec<PublicIncidentUpdate>,
}

#[derive(Debug, Serialize)]
struct PublicStatusResponse {
    organization: PublicOrganization,
    overall_status: &'static str,
    monitors: Vec<PublicMonitor>,
    incidents: Vec<PublicIncident>,
}

fn sanitize_public_root_cause(raw: Option<String>) -> Option<String> {
    let text = raw?.trim().to_string();
    if text.is_empty() {
        return None;
    }
    let lower = text.to_ascii_lowercase();
    if text.starts_with("HTTP ") || lower.contains("unexpected http status") {
        let code_word = text
            .split_whitespace()
            .find(|tok| tok.len() == 3 && tok.bytes().all(|b| b.is_ascii_digit()));
        return match code_word {
            Some(c) => Some(format!("HTTP {c}")),
            None if lower.contains("5") => Some("HTTP 5xx".to_string()),
            None if lower.contains("4") => Some("HTTP 4xx".to_string()),
            None => Some("HTTP error".to_string()),
        };
    }
    if lower.contains("timeout") || lower.contains("timed out") {
        return Some("Upstream timeout".to_string());
    }
    if lower.contains("tls") || lower.contains("ssl") || lower.contains("certificate") || lower.contains("handshake") {
        return Some("TLS handshake error".to_string());
    }
    if lower.contains("dns") || lower.contains("resolve") || lower.contains("lookup") {
        return Some("DNS resolution error".to_string());
    }
    if lower.contains("assertion") || lower.contains("json pointer") || lower.contains("substring") || lower.contains("not valid json") {
        return Some("Assertion failed".to_string());
    }
    if lower.contains("ssrf") || lower.contains("blocked") {
        return Some("Target blocked".to_string());
    }
    if lower.contains("connect") || lower.contains("refused") || lower.contains("reset") || lower.contains("network") || lower.contains("http://") || lower.contains("https://") {
        return Some("Connection failed".to_string());
    }
    Some("Service check failed".to_string())
}

const PUBLIC_MAX_CONCURRENT: usize = 30;
static PUBLIC_SEMAPHORE: std::sync::OnceLock<tokio::sync::Semaphore> = std::sync::OnceLock::new();

async fn get_public_status(
    State(state): State<AppState>,
    Path(org_slug): Path<String>,
) -> Result<impl IntoResponse, ApiError> {
    let sem = PUBLIC_SEMAPHORE.get_or_init(|| tokio::sync::Semaphore::new(PUBLIC_MAX_CONCURRENT));
    let _permit = sem
        .try_acquire()
        .map_err(|_| ApiError::TooManyRequests("public status endpoint busy, retry shortly".to_string()))?;
    let mut tx = with_public(&state.db)
        .await
        .map_err(|e| internal("begin public", e))?;

    // RLS on relaypulse_public enforces status_page_enabled = true.
    let org_row = sqlx::query("SELECT id, name, slug FROM organizations WHERE slug = $1")
        .bind(&org_slug)
        .fetch_optional(&mut *tx)
        .await
        .map_err(|e| internal("query public organization", e))?
        .ok_or(ApiError::NotFound)?;

    let org_id: Uuid = org_row.get("id");
    let organization = PublicOrganization {
        name: org_row.get("name"),
        slug: org_row.get("slug"),
    };

    // RLS on relaypulse_public enforces is_public = true.
    let monitor_rows = sqlx::query(
        "SELECT id, name, status, environment, \
                to_char(last_checked_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') AS last_checked_at \
         FROM monitors \
         WHERE organization_id = $1 \
         ORDER BY name ASC, id ASC",
    )
    .bind(org_id)
    .fetch_all(&mut *tx)
    .await
    .map_err(|e| internal("query public monitors", e))?;

    let rollup_rows = sqlx::query(
        "SELECT monitor_id, \
                to_char(day, 'YYYY-MM-DD') AS day, \
                total_checks, \
                successful_checks, \
                avg_latency_ms, \
                p95_latency_ms, \
                downtime_seconds \
         FROM monitor_daily_rollups \
         WHERE organization_id = $1 \
           AND day >= (now() AT TIME ZONE 'UTC')::date - 89 \
         ORDER BY day ASC",
    )
    .bind(org_id)
    .fetch_all(&mut *tx)
    .await
    .map_err(|e| internal("query public rollups", e))?;

    let mut rollups_by_monitor: HashMap<Uuid, Vec<PublicRollupDay>> = HashMap::new();
    for r in rollup_rows {
        let monitor_id: Uuid = r.get("monitor_id");
        let total_checks: i32 = r.get("total_checks");
        let successful_checks: i32 = r.get("successful_checks");
        let uptime_pct = if total_checks == 0 {
            None
        } else {
            Some((successful_checks as f64 / total_checks as f64) * 100.0)
        };
        rollups_by_monitor
            .entry(monitor_id)
            .or_default()
            .push(PublicRollupDay {
                day: r.get("day"),
                total_checks,
                successful_checks,
                uptime_pct,
                avg_latency_ms: r.get("avg_latency_ms"),
                p95_latency_ms: r.get("p95_latency_ms"),
                downtime_seconds: r.get("downtime_seconds"),
            });
    }

    let monitors: Vec<PublicMonitor> = monitor_rows
        .into_iter()
        .map(|r| {
            let id: Uuid = r.get("id");
            PublicMonitor {
                id,
                name: r.get("name"),
                status: r.get("status"),
                environment: r.get("environment"),
                last_checked_at: r.get("last_checked_at"),
                days: rollups_by_monitor.remove(&id).unwrap_or_default(),
            }
        })
        .collect();

    // RLS on relaypulse_public enforces public monitor.
    let incident_rows = sqlx::query(
        "SELECT id, monitor_id, status, severity, \
                to_char(opened_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') AS opened_at, \
                to_char(acknowledged_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') AS acknowledged_at, \
                to_char(resolved_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') AS resolved_at, \
                mttr_seconds, root_cause \
         FROM incidents \
         WHERE organization_id = $1 \
         ORDER BY opened_at DESC, id DESC \
         LIMIT 20",
    )
    .bind(org_id)
    .fetch_all(&mut *tx)
    .await
    .map_err(|e| internal("query public incidents", e))?;

    let incident_ids: Vec<Uuid> = incident_rows.iter().map(|r| r.get("id")).collect();
    let mut updates_by_incident: HashMap<Uuid, Vec<PublicIncidentUpdate>> = HashMap::new();
    if !incident_ids.is_empty() {
        // RLS on relaypulse_public enforces is_public = true.
        let update_rows = sqlx::query(
            "SELECT id, incident_id, message, \
                    to_char(created_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') AS created_at \
             FROM incident_updates \
             WHERE incident_id = ANY($1) \
             ORDER BY created_at ASC, id ASC",
        )
        .bind(&incident_ids)
        .fetch_all(&mut *tx)
        .await
        .map_err(|e| internal("query public incident updates", e))?;

        for r in update_rows {
            let incident_id: Uuid = r.get("incident_id");
            updates_by_incident
                .entry(incident_id)
                .or_default()
                .push(PublicIncidentUpdate {
                    id: r.get("id"),
                    message: r.get("message"),
                    created_at: r.get("created_at"),
                });
        }
    }

    tx.commit().await.map_err(|e| internal("commit public", e))?;

    let incidents: Vec<PublicIncident> = incident_rows
        .into_iter()
        .map(|r| {
            let id: Uuid = r.get("id");
            PublicIncident {
                id,
                monitor_id: r.get("monitor_id"),
                status: r.get("status"),
                severity: r.get("severity"),
                opened_at: r.get("opened_at"),
                acknowledged_at: r.get("acknowledged_at"),
                resolved_at: r.get("resolved_at"),
                mttr_seconds: r.get("mttr_seconds"),
                root_cause: sanitize_public_root_cause(r.get("root_cause")),
                updates: updates_by_incident.remove(&id).unwrap_or_default(),
            }
        })
        .collect();

    let overall_status = if monitors.iter().any(|m| m.status == "down") {
        "major_outage"
    } else if monitors.iter().any(|m| m.status == "degraded") {
        "partial_degradation"
    } else {
        "operational"
    };

    Ok((
        StatusCode::OK,
        [(header::CACHE_CONTROL, CACHE_CONTROL_HEADER)],
        Json(PublicStatusResponse {
            organization,
            overall_status,
            monitors,
            incidents,
        }),
    ))
}

#[cfg(test)]
mod tests {
    use super::sanitize_public_root_cause;

    #[test]
    fn sanitizes_internal_urls_and_errors() {
        assert_eq!(sanitize_public_root_cause(None), None);
        assert_eq!(sanitize_public_root_cause(Some("  ".into())), None);
        assert_eq!(
            sanitize_public_root_cause(Some("HTTP 503 Service Unavailable".into())),
            Some("HTTP 503".into())
        );
        assert_eq!(
            sanitize_public_root_cause(Some("unexpected HTTP status 502".into())),
            Some("HTTP 502".into())
        );
        assert_eq!(
            sanitize_public_root_cause(Some(
                "error sending request for url (https://secret.internal:8443/health): operation timed out".into()
            )),
            Some("Upstream timeout".into())
        );
        assert_eq!(
            sanitize_public_root_cause(Some(
                "error sending request for url (https://secret.internal/api): invalid peer certificate".into()
            )),
            Some("TLS handshake error".into())
        );
        assert_eq!(
            sanitize_public_root_cause(Some(
                "error sending request for url (https://secret.internal/api): tcp connect error: connection refused".into()
            )),
            Some("Connection failed".into())
        );
        assert_eq!(
            sanitize_public_root_cause(Some("JSON pointer '/status' not found".into())),
            Some("Assertion failed".into())
        );
    }
}
