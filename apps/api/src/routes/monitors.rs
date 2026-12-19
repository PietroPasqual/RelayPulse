use axum::{
    extract::{Path, State},
    http::StatusCode,
    routing::get,
    Json, Router,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::Row;
use uuid::Uuid;

use super::orgs::{internal, lock_org};
use crate::{
    audit::{append_audit, AuditEntry},
    auth::AuthContext,
    db::with_org,
    extract::{clamp_limit, decode_cursor, encode_cursor, ApiJson, ApiQuery},
    metrics::{query_monitor_metrics, MetricsWindow, MonitorMetrics},
    monitor_input::{validate_create, validate_patch, CreateMonitor, FieldError, PatchMonitor, PatchStatus},
    monitor_state::{resume, MonitorState, MonitorStatus},
    rbac::{can, Action, Env},
    ssrf::{resolve_checked, SsrfError},
    ApiError, AppState,
};

pub fn router() -> Router<AppState> {
    Router::new()
        .route(
            "/api/v1/orgs/{org_id}/monitors",
            get(list_monitors).post(create_monitor),
        )
        .route(
            "/api/v1/orgs/{org_id}/monitors/{monitor_id}",
            get(get_monitor).patch(patch_monitor).delete(delete_monitor),
        )
        .route(
            "/api/v1/orgs/{org_id}/monitors/{monitor_id}/metrics",
            get(get_monitor_metrics),
        )
}

const MAX_CURSOR_MICROS: i64 = 253_402_300_799_000_000;

const MONITOR_COLS: &str = "id, organization_id, environment, name, url, method, header_names, body, \
    interval_sec, timeout_ms, expected_status_min, expected_status_max, \
    expect_body_contains, expect_json_pointer, expect_json_value, \
    degraded_ms, degraded_threshold, failure_threshold, recovery_threshold, \
    status, consecutive_failures, consecutive_successes, consecutive_degraded, \
    to_char(next_check_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') AS next_check_at, \
    to_char(last_checked_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') AS last_checked_at, \
    is_public, created_by, \
    to_char(created_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') AS created_at, \
    to_char(updated_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') AS updated_at";

#[derive(Debug, Serialize)]
struct MonitorView {
    id: Uuid,
    organization_id: Uuid,
    environment: String,
    name: String,
    url: String,
    method: String,
    header_names: Vec<String>,
    body: Option<String>,
    interval_sec: i32,
    timeout_ms: i32,
    expected_status_min: i32,
    expected_status_max: i32,
    expect_body_contains: Option<String>,
    expect_json_pointer: Option<String>,
    expect_json_value: Option<String>,
    degraded_ms: i32,
    degraded_threshold: i32,
    failure_threshold: i32,
    recovery_threshold: i32,
    status: String,
    consecutive_failures: i32,
    consecutive_successes: i32,
    consecutive_degraded: i32,
    next_check_at: String,
    last_checked_at: Option<String>,
    is_public: bool,
    created_by: Option<Uuid>,
    created_at: String,
    updated_at: String,
}

fn row_to_view(r: &sqlx::postgres::PgRow) -> MonitorView {
    MonitorView {
        id: r.get("id"),
        organization_id: r.get("organization_id"),
        environment: r.get("environment"),
        name: r.get("name"),
        url: r.get("url"),
        method: r.get("method"),
        header_names: r.get("header_names"),
        body: r.get("body"),
        interval_sec: r.get("interval_sec"),
        timeout_ms: r.get("timeout_ms"),
        expected_status_min: r.get("expected_status_min"),
        expected_status_max: r.get("expected_status_max"),
        expect_body_contains: r.get("expect_body_contains"),
        expect_json_pointer: r.get("expect_json_pointer"),
        expect_json_value: r.get("expect_json_value"),
        degraded_ms: r.get("degraded_ms"),
        degraded_threshold: r.get("degraded_threshold"),
        failure_threshold: r.get("failure_threshold"),
        recovery_threshold: r.get("recovery_threshold"),
        status: r.get("status"),
        consecutive_failures: r.get("consecutive_failures"),
        consecutive_successes: r.get("consecutive_successes"),
        consecutive_degraded: r.get("consecutive_degraded"),
        next_check_at: r.get("next_check_at"),
        last_checked_at: r.get("last_checked_at"),
        is_public: r.get("is_public"),
        created_by: r.get("created_by"),
        created_at: r.get("created_at"),
        updated_at: r.get("updated_at"),
    }
}

fn validation_error(errors: Vec<FieldError>) -> ApiError {
    let msg = errors
        .into_iter()
        .map(|e| format!("{}: {}", e.field, e.message))
        .collect::<Vec<_>>()
        .join("; ");
    ApiError::BadRequest(msg)
}

fn parse_monitor_id(raw: &str) -> Result<Uuid, ApiError> {
    Uuid::parse_str(raw).map_err(|_| ApiError::BadRequest("invalid monitor id".to_string()))
}

async fn check_url_ssrf(state: &AppState, url: &url::Url) -> Result<(), ApiError> {
    match resolve_checked(&*state.resolver, url, &state.ssrf).await {
        Ok(_) => Ok(()),
        // DNS resolution failures (e.g. NXDOMAIN) are tolerated at config time.
        Err(SsrfError::Resolve(_) | SsrfError::NoAddresses) => Ok(()),
        Err(e) => Err(ApiError::BadRequest(e.to_string())),
    }
}

async fn create_monitor(
    State(state): State<AppState>,
    ctx: AuthContext,
    ApiJson(body): ApiJson<CreateMonitor>,
) -> Result<(StatusCode, Json<MonitorView>), ApiError> {
    let valid = validate_create(body).map_err(validation_error)?;
    if !can(ctx.role, Action::MonitorCreate, valid.environment) {
        return Err(ApiError::Forbidden);
    }
    check_url_ssrf(&state, &valid.url).await?;

    let (headers_encrypted, header_names) = if valid.headers.is_empty() {
        (None, Vec::new())
    } else {
        let encrypted = state.header_cipher.encrypt(&valid.headers).map_err(|e| {
            tracing::error!(error = %e, "encrypt monitor headers");
            ApiError::Internal
        })?;
        let names: Vec<String> = valid.headers.keys().cloned().collect();
        (Some(encrypted), names)
    };

    let max_monitors: i64 = std::env::var("MAX_MONITORS_PER_ORG")
        .ok()
        .and_then(|v| v.trim().parse::<i64>().ok())
        .filter(|&v| v > 0)
        .unwrap_or(20);

    let mut tx = with_org(&state.db, Some(ctx.org_id), Some(ctx.user_id))
        .await
        .map_err(|e| internal("begin", e))?;
    lock_org(&mut tx, ctx.org_id, "FOR UPDATE").await?;
    let existing_monitors: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM monitors WHERE organization_id = $1",
    )
    .bind(ctx.org_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| internal("count monitors", e))?;
    if existing_monitors >= max_monitors {
        return Err(ApiError::UnprocessableEntity(format!(
            "monitor quota exceeded (max {max_monitors} per organization)"
        )));
    }

    let row = sqlx::query(&format!(
        "INSERT INTO monitors ( \
            organization_id, environment, name, url, method, headers_encrypted, header_names, body, \
            interval_sec, timeout_ms, expected_status_min, expected_status_max, \
            expect_body_contains, expect_json_pointer, expect_json_value, \
            degraded_ms, degraded_threshold, failure_threshold, recovery_threshold, \
            is_public, created_by \
         ) VALUES ( \
            $1, $2, $3, $4, $5, $6, $7, $8, \
            $9, $10, $11, $12, \
            $13, $14, $15, \
            $16, $17, $18, $19, \
            $20, $21 \
         ) RETURNING {MONITOR_COLS}"
    ))
    .bind(ctx.org_id)
    .bind(valid.environment.to_string())
    .bind(&valid.name)
    .bind(valid.url.as_str())
    .bind(&valid.method)
    .bind(headers_encrypted)
    .bind(&header_names)
    .bind(&valid.body)
    .bind(valid.interval_sec)
    .bind(valid.timeout_ms)
    .bind(valid.expected_status_min)
    .bind(valid.expected_status_max)
    .bind(&valid.expect_body_contains)
    .bind(&valid.expect_json_pointer)
    .bind(&valid.expect_json_value)
    .bind(valid.degraded_ms)
    .bind(valid.degraded_threshold)
    .bind(valid.failure_threshold)
    .bind(valid.recovery_threshold)
    .bind(valid.is_public)
    .bind(ctx.user_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| internal("insert monitor", e))?;

    let view = row_to_view(&row);
    append_audit(
        &mut tx,
        AuditEntry {
            organization_id: ctx.org_id,
            actor_id: Some(ctx.user_id),
            actor_type: "user",
            action: "CREATE",
            resource_type: "monitor",
            resource_id: view.id.to_string(),
            ip_address: None,
            before_state: None,
            after_state: serde_json::to_value(&view).ok(),
        },
    )
    .await
    .map_err(|e| internal("audit monitor create", e))?;

    tx.commit().await.map_err(|e| internal("commit", e))?;

    Ok((StatusCode::CREATED, Json(view)))
}

#[derive(Deserialize)]
struct ListParams {
    environment: Option<Env>,
    status: Option<String>,
    cursor: Option<String>,
    limit: Option<i64>,
}

async fn list_monitors(
    State(state): State<AppState>,
    ctx: AuthContext,
    ApiQuery(p): ApiQuery<ListParams>,
) -> Result<Json<Value>, ApiError> {
    let limit = clamp_limit(p.limit);
    let status_filter: Option<String> = match p.status.as_deref() {
        None => None,
        Some(s) => {
            let parsed: MonitorStatus = s
                .parse()
                .map_err(|_| ApiError::BadRequest("invalid status filter".to_string()))?;
            Some(parsed.as_str().to_string())
        }
    };
    let env_filter = p.environment.map(|e| e.to_string());

    let after: Option<(i64, Uuid)> = match p.cursor.as_deref() {
        None => None,
        Some(c) => {
            let raw = decode_cursor(c)?;
            let bad = || ApiError::BadRequest("invalid cursor".to_string());
            let (micros, id) = raw.split_once('.').ok_or_else(bad)?;
            let micros = micros.parse::<i64>().map_err(|_| bad())?;
            if !(0..=MAX_CURSOR_MICROS).contains(&micros) {
                return Err(bad());
            }
            Some((micros, Uuid::parse_str(id).map_err(|_| bad())?))
        }
    };

    let mut tx = with_org(&state.db, Some(ctx.org_id), Some(ctx.user_id))
        .await
        .map_err(|e| internal("begin", e))?;

    let rows = sqlx::query(&format!(
        "SELECT {MONITOR_COLS}, \
                (extract(epoch FROM created_at) * 1000000)::bigint AS micros \
         FROM monitors \
         WHERE organization_id = $1 \
           AND ($2::text IS NULL OR environment = $2) \
           AND ($3::text IS NULL OR status = $3) \
           AND ($4::bigint IS NULL OR \
                (created_at, id) > (timestamptz 'epoch' + $4::bigint * interval '1 microsecond', $5::uuid)) \
         ORDER BY created_at, id \
         LIMIT $6"
    ))
    .bind(ctx.org_id)
    .bind(env_filter)
    .bind(status_filter)
    .bind(after.map(|a| a.0))
    .bind(after.map(|a| a.1))
    .bind(limit + 1)
    .fetch_all(&mut *tx)
    .await
    .map_err(|e| internal("list monitors", e))?;

    tx.commit().await.map_err(|e| internal("commit", e))?;

    let has_more = rows.len() as i64 > limit;
    let page = &rows[..rows.len().min(limit as usize)];
    let next_cursor = if has_more {
        page.last().map(|r| {
            encode_cursor(&format!(
                "{}.{}",
                r.get::<i64, _>("micros"),
                r.get::<Uuid, _>("id")
            ))
        })
    } else {
        None
    };
    let items: Vec<MonitorView> = page.iter().map(row_to_view).collect();
    Ok(Json(json!({ "items": items, "next_cursor": next_cursor })))
}

async fn get_monitor(
    State(state): State<AppState>,
    ctx: AuthContext,
    Path((_org, monitor_raw)): Path<(String, String)>,
) -> Result<Json<MonitorView>, ApiError> {
    let monitor_id = parse_monitor_id(&monitor_raw)?;
    let mut tx = with_org(&state.db, Some(ctx.org_id), Some(ctx.user_id))
        .await
        .map_err(|e| internal("begin", e))?;

    let row = sqlx::query(&format!(
        "SELECT {MONITOR_COLS} FROM monitors WHERE organization_id = $1 AND id = $2"
    ))
    .bind(ctx.org_id)
    .bind(monitor_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|e| internal("get monitor", e))?
    .ok_or(ApiError::NotFound)?;

    tx.commit().await.map_err(|e| internal("commit", e))?;
    Ok(Json(row_to_view(&row)))
}

async fn patch_monitor(
    State(state): State<AppState>,
    ctx: AuthContext,
    Path((_org, monitor_raw)): Path<(String, String)>,
    ApiJson(body): ApiJson<PatchMonitor>,
) -> Result<Json<MonitorView>, ApiError> {
    let monitor_id = parse_monitor_id(&monitor_raw)?;
    let patch = validate_patch(body).map_err(validation_error)?;

    if let Some(ref url) = patch.url {
        check_url_ssrf(&state, url).await?;
    }

    let mut tx = with_org(&state.db, Some(ctx.org_id), Some(ctx.user_id))
        .await
        .map_err(|e| internal("begin", e))?;

    let stored = sqlx::query(&format!(
        "SELECT {MONITOR_COLS} \
         FROM monitors \
         WHERE organization_id = $1 AND id = $2 \
         FOR UPDATE"
    ))
    .bind(ctx.org_id)
    .bind(monitor_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|e| internal("lock monitor", e))?
    .ok_or(ApiError::NotFound)?;

    let before_view = row_to_view(&stored);

    let stored_env_raw: String = stored.get("environment");
    let stored_env: Env = stored_env_raw.parse().map_err(|_| {
        tracing::error!("unknown environment value in monitors");
        ApiError::Internal
    })?;
    if !can(ctx.role, Action::MonitorEdit, stored_env) {
        return Err(ApiError::Forbidden);
    }

    // Validate merged invariants against stored fields before touching the row.
    let stored_method: String = stored.get("method");
    let merged_method = patch.method.as_deref().unwrap_or(&stored_method);
    let stored_body: Option<String> = stored.get("body");
    let merged_body = patch.body.as_ref().or(stored_body.as_ref());
    if merged_body.is_some() && merged_method != "POST" {
        return Err(ApiError::BadRequest(
            "body: body is only allowed when method is POST".to_string(),
        ));
    }

    let stored_min: i32 = stored.get("expected_status_min");
    let stored_max: i32 = stored.get("expected_status_max");
    let merged_min = patch.expected_status_min.unwrap_or(stored_min);
    let merged_max = patch.expected_status_max.unwrap_or(stored_max);
    if merged_min > merged_max {
        return Err(ApiError::BadRequest(
            "expected_status_min: expected_status_min must be less than or equal to expected_status_max"
                .to_string(),
        ));
    }

    let stored_timeout: i32 = stored.get("timeout_ms");
    let stored_degraded: i32 = stored.get("degraded_ms");
    let merged_timeout = patch.timeout_ms.unwrap_or(stored_timeout);
    let merged_degraded = patch.degraded_ms.unwrap_or(stored_degraded);
    if merged_degraded < 100 || merged_degraded > merged_timeout {
        return Err(ApiError::BadRequest(
            "degraded_ms: degraded_ms must be between 100 and timeout_ms".to_string(),
        ));
    }

    let stored_ptr: Option<String> = stored.get("expect_json_pointer");
    let stored_val: Option<String> = stored.get("expect_json_value");
    let merged_ptr = patch
        .expect_json_pointer
        .as_deref()
        .or(stored_ptr.as_deref());
    let merged_val = patch.expect_json_value.as_ref().or(stored_val.as_ref());
    if merged_val.is_some() && merged_ptr.unwrap_or("").is_empty() {
        return Err(ApiError::BadRequest(
            "expect_json_value: expect_json_value requires a non-empty expect_json_pointer"
                .to_string(),
        ));
    }

    // Status & counter transitions.
    let stored_status_raw: String = stored.get("status");
    let stored_status: MonitorStatus = stored_status_raw.parse().map_err(|_| {
        tracing::error!("unknown status value in monitors");
        ApiError::Internal
    })?;
    let stored_failures: i32 = stored.get("consecutive_failures");
    let stored_successes: i32 = stored.get("consecutive_successes");
    let stored_degraded_cnt: i32 = stored.get("consecutive_degraded");

    let (new_status, new_failures, new_successes, new_degraded, reset_next_check) =
        match patch.status {
            None => (
                stored_status.as_str().to_string(),
                stored_failures,
                stored_successes,
                stored_degraded_cnt,
                false,
            ),
            Some(PatchStatus::Paused) => (
                MonitorStatus::Paused.as_str().to_string(),
                stored_failures,
                stored_successes,
                stored_degraded_cnt,
                false,
            ),
            Some(PatchStatus::Active) => {
                if stored_status == MonitorStatus::Paused {
                    let current = MonitorState {
                        status: stored_status,
                        consecutive_failures: stored_failures.max(0) as u32,
                        consecutive_successes: stored_successes.max(0) as u32,
                        consecutive_degraded: stored_degraded_cnt.max(0) as u32,
                    };
                    let resumed = resume(&current);
                    (
                        resumed.status.as_str().to_string(),
                        resumed.consecutive_failures as i32,
                        resumed.consecutive_successes as i32,
                        resumed.consecutive_degraded as i32,
                        true,
                    )
                } else {
                    (
                        stored_status.as_str().to_string(),
                        stored_failures,
                        stored_successes,
                        stored_degraded_cnt,
                        false,
                    )
                }
            }
        };

    // Headers: replace wholesale when present in PATCH.
    let (update_headers, new_headers_encrypted, new_header_names) = match patch.headers {
        Some(ref headers) if headers.is_empty() => (true, None, Vec::new()),
        Some(ref headers) => {
            let encrypted = state.header_cipher.encrypt(headers).map_err(|e| {
                tracing::error!(error = %e, "encrypt monitor headers");
                ApiError::Internal
            })?;
            let names: Vec<String> = headers.keys().cloned().collect();
            (true, Some(encrypted), names)
        }
        None => (false, None, Vec::new()),
    };

    let row = sqlx::query(&format!(
        "UPDATE monitors SET \
            name = COALESCE($3, name), \
            url = COALESCE($4, url), \
            method = COALESCE($5, method), \
            headers_encrypted = CASE WHEN $6 THEN $7 ELSE headers_encrypted END, \
            header_names = CASE WHEN $6 THEN $8 ELSE header_names END, \
            body = COALESCE($9, body), \
            interval_sec = COALESCE($10, interval_sec), \
            timeout_ms = COALESCE($11, timeout_ms), \
            expected_status_min = COALESCE($12, expected_status_min), \
            expected_status_max = COALESCE($13, expected_status_max), \
            expect_body_contains = COALESCE($14, expect_body_contains), \
            expect_json_pointer = COALESCE($15, expect_json_pointer), \
            expect_json_value = COALESCE($16, expect_json_value), \
            degraded_ms = COALESCE($17, degraded_ms), \
            degraded_threshold = COALESCE($18, degraded_threshold), \
            failure_threshold = COALESCE($19, failure_threshold), \
            recovery_threshold = COALESCE($20, recovery_threshold), \
            is_public = COALESCE($21, is_public), \
            status = $22, \
            consecutive_failures = $23, \
            consecutive_successes = $24, \
            consecutive_degraded = $25, \
            next_check_at = CASE WHEN $26 THEN now() ELSE next_check_at END, \
            updated_at = now() \
         WHERE organization_id = $1 AND id = $2 \
         RETURNING {MONITOR_COLS}"
    ))
    .bind(ctx.org_id)
    .bind(monitor_id)
    .bind(&patch.name)
    .bind(patch.url.as_ref().map(|u| u.as_str()))
    .bind(&patch.method)
    .bind(update_headers)
    .bind(new_headers_encrypted)
    .bind(&new_header_names)
    .bind(&patch.body)
    .bind(patch.interval_sec)
    .bind(patch.timeout_ms)
    .bind(patch.expected_status_min)
    .bind(patch.expected_status_max)
    .bind(&patch.expect_body_contains)
    .bind(&patch.expect_json_pointer)
    .bind(&patch.expect_json_value)
    .bind(patch.degraded_ms)
    .bind(patch.degraded_threshold)
    .bind(patch.failure_threshold)
    .bind(patch.recovery_threshold)
    .bind(patch.is_public)
    .bind(&new_status)
    .bind(new_failures)
    .bind(new_successes)
    .bind(new_degraded)
    .bind(reset_next_check)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| internal("update monitor", e))?;

    let after_view = row_to_view(&row);
    append_audit(
        &mut tx,
        AuditEntry {
            organization_id: ctx.org_id,
            actor_id: Some(ctx.user_id),
            actor_type: "user",
            action: "UPDATE",
            resource_type: "monitor",
            resource_id: monitor_id.to_string(),
            ip_address: None,
            before_state: serde_json::to_value(&before_view).ok(),
            after_state: serde_json::to_value(&after_view).ok(),
        },
    )
    .await
    .map_err(|e| internal("audit monitor update", e))?;

    tx.commit().await.map_err(|e| internal("commit", e))?;
    Ok(Json(after_view))
}

async fn delete_monitor(
    State(state): State<AppState>,
    ctx: AuthContext,
    Path((_org, monitor_raw)): Path<(String, String)>,
) -> Result<StatusCode, ApiError> {
    let monitor_id = parse_monitor_id(&monitor_raw)?;
    let mut tx = with_org(&state.db, Some(ctx.org_id), Some(ctx.user_id))
        .await
        .map_err(|e| internal("begin", e))?;

    let stored = sqlx::query(&format!(
        "SELECT {MONITOR_COLS} FROM monitors WHERE organization_id = $1 AND id = $2 FOR UPDATE"
    ))
    .bind(ctx.org_id)
    .bind(monitor_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|e| internal("lock monitor", e))?
    .ok_or(ApiError::NotFound)?;

    let before_view = row_to_view(&stored);
    let stored_env: Env = before_view.environment.parse().map_err(|_| {
        tracing::error!("unknown environment value in monitors");
        ApiError::Internal
    })?;
    if !can(ctx.role, Action::MonitorDelete, stored_env) {
        return Err(ApiError::Forbidden);
    }

    sqlx::query("DELETE FROM monitors WHERE organization_id = $1 AND id = $2")
        .bind(ctx.org_id)
        .bind(monitor_id)
        .execute(&mut *tx)
        .await
        .map_err(|e| internal("delete monitor", e))?;

    append_audit(
        &mut tx,
        AuditEntry {
            organization_id: ctx.org_id,
            actor_id: Some(ctx.user_id),
            actor_type: "user",
            action: "DELETE",
            resource_type: "monitor",
            resource_id: monitor_id.to_string(),
            ip_address: None,
            before_state: serde_json::to_value(&before_view).ok(),
            after_state: None,
        },
    )
    .await
    .map_err(|e| internal("audit monitor delete", e))?;

    tx.commit().await.map_err(|e| internal("commit", e))?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
struct MetricsParams {
    window: Option<String>,
}

async fn get_monitor_metrics(
    State(state): State<AppState>,
    ctx: AuthContext,
    Path((_org, monitor_raw)): Path<(String, String)>,
    ApiQuery(p): ApiQuery<MetricsParams>,
) -> Result<Json<MonitorMetrics>, ApiError> {
    let window: MetricsWindow = p.window.as_deref().unwrap_or("24h").parse()?;
    let monitor_id = parse_monitor_id(&monitor_raw)?;

    let mut tx = with_org(&state.db, Some(ctx.org_id), Some(ctx.user_id))
        .await
        .map_err(|e| internal("begin", e))?;

    let exists: Option<Uuid> = sqlx::query_scalar(
        "SELECT id FROM monitors WHERE organization_id = $1 AND id = $2",
    )
    .bind(ctx.org_id)
    .bind(monitor_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|e| internal("get monitor", e))?;
    if exists.is_none() {
        return Err(ApiError::NotFound);
    }

    let metrics = query_monitor_metrics(&mut tx, ctx.org_id, monitor_id, window)
        .await
        .map_err(|e| internal("query metrics", e))?;

    tx.commit().await.map_err(|e| internal("commit", e))?;
    Ok(Json(metrics))
}
