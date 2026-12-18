use axum::{
    extract::{Path, State},
    http::StatusCode,
    routing::{get, post},
    Json, Router,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::Row;
use uuid::Uuid;

use super::orgs::internal;
use crate::{
    auth::AuthContext,
    db::with_org,
    extract::{clamp_limit, decode_cursor, encode_cursor, ApiJson, ApiQuery},
    rbac::{can, Action, Env},
    webhook_events::emit_event,
    ApiError, AppState,
};

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/api/v1/orgs/{org_id}/incidents", get(list_incidents))
        .route(
            "/api/v1/orgs/{org_id}/incidents/{incident_id}",
            get(get_incident),
        )
        .route(
            "/api/v1/orgs/{org_id}/incidents/{incident_id}/ack",
            post(ack_incident),
        )
        .route(
            "/api/v1/orgs/{org_id}/incidents/{incident_id}/updates",
            post(post_update),
        )
}

const MAX_CURSOR_MICROS: i64 = 253_402_300_799_000_000;

const INCIDENT_COLS: &str = "id, organization_id, monitor_id, status, severity, \
    to_char(opened_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') AS opened_at, \
    to_char(acknowledged_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') AS acknowledged_at, \
    acknowledged_by, \
    to_char(resolved_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') AS resolved_at, \
    mttr_seconds, root_cause";

const UPDATE_COLS: &str = "id, incident_id, organization_id, author_id, message, is_public, \
    to_char(created_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') AS created_at";

#[derive(Debug, Serialize)]
struct IncidentView {
    id: Uuid,
    organization_id: Uuid,
    monitor_id: Uuid,
    status: String,
    severity: String,
    opened_at: String,
    acknowledged_at: Option<String>,
    acknowledged_by: Option<Uuid>,
    resolved_at: Option<String>,
    mttr_seconds: Option<i32>,
    root_cause: Option<String>,
}

#[derive(Debug, Serialize)]
struct IncidentUpdateView {
    id: Uuid,
    incident_id: Uuid,
    organization_id: Uuid,
    author_id: Option<Uuid>,
    message: String,
    is_public: bool,
    created_at: String,
}

#[derive(Debug, Serialize)]
struct IncidentDetailView {
    #[serde(flatten)]
    incident: IncidentView,
    updates: Vec<IncidentUpdateView>,
}

fn row_to_view(r: &sqlx::postgres::PgRow) -> IncidentView {
    IncidentView {
        id: r.get("id"),
        organization_id: r.get("organization_id"),
        monitor_id: r.get("monitor_id"),
        status: r.get("status"),
        severity: r.get("severity"),
        opened_at: r.get("opened_at"),
        acknowledged_at: r.get("acknowledged_at"),
        acknowledged_by: r.get("acknowledged_by"),
        resolved_at: r.get("resolved_at"),
        mttr_seconds: r.get("mttr_seconds"),
        root_cause: r.get("root_cause"),
    }
}

fn row_to_update_view(r: &sqlx::postgres::PgRow) -> IncidentUpdateView {
    IncidentUpdateView {
        id: r.get("id"),
        incident_id: r.get("incident_id"),
        organization_id: r.get("organization_id"),
        author_id: r.get("author_id"),
        message: r.get("message"),
        is_public: r.get("is_public"),
        created_at: r.get("created_at"),
    }
}

fn parse_incident_id(raw: &str) -> Result<Uuid, ApiError> {
    Uuid::parse_str(raw).map_err(|_| ApiError::BadRequest("invalid incident id".to_string()))
}

#[derive(Deserialize)]
struct ListParams {
    status: Option<String>,
    monitor_id: Option<String>,
    cursor: Option<String>,
    limit: Option<i64>,
}

async fn list_incidents(
    State(state): State<AppState>,
    ctx: AuthContext,
    ApiQuery(p): ApiQuery<ListParams>,
) -> Result<Json<Value>, ApiError> {
    let limit = clamp_limit(p.limit);
    let status_filter = match p.status.as_deref() {
        None => None,
        Some(s @ ("open" | "acknowledged" | "resolved")) => Some(s.to_string()),
        Some(_) => return Err(ApiError::BadRequest("invalid status filter".to_string())),
    };
    let monitor_filter = match p.monitor_id.as_deref() {
        None => None,
        Some(s) => Some(
            Uuid::parse_str(s)
                .map_err(|_| ApiError::BadRequest("invalid monitor_id filter".to_string()))?,
        ),
    };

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
        "SELECT {INCIDENT_COLS}, \
                (extract(epoch FROM opened_at) * 1000000)::bigint AS micros \
         FROM incidents \
         WHERE organization_id = $1 \
           AND ($2::text IS NULL OR status = $2) \
           AND ($3::uuid IS NULL OR monitor_id = $3) \
           AND ($4::bigint IS NULL OR \
                (opened_at, id) < (timestamptz 'epoch' + $4::bigint * interval '1 microsecond', $5::uuid)) \
         ORDER BY opened_at DESC, id DESC \
         LIMIT $6"
    ))
    .bind(ctx.org_id)
    .bind(status_filter)
    .bind(monitor_filter)
    .bind(after.map(|a| a.0))
    .bind(after.map(|a| a.1))
    .bind(limit + 1)
    .fetch_all(&mut *tx)
    .await
    .map_err(|e| internal("list incidents", e))?;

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
    let items: Vec<IncidentView> = page.iter().map(row_to_view).collect();
    Ok(Json(json!({ "items": items, "next_cursor": next_cursor })))
}

async fn get_incident(
    State(state): State<AppState>,
    ctx: AuthContext,
    Path((_org, incident_raw)): Path<(String, String)>,
) -> Result<Json<IncidentDetailView>, ApiError> {
    let incident_id = parse_incident_id(&incident_raw)?;
    let mut tx = with_org(&state.db, Some(ctx.org_id), Some(ctx.user_id))
        .await
        .map_err(|e| internal("begin", e))?;

    let row = sqlx::query(&format!(
        "SELECT {INCIDENT_COLS} FROM incidents WHERE organization_id = $1 AND id = $2"
    ))
    .bind(ctx.org_id)
    .bind(incident_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|e| internal("get incident", e))?
    .ok_or(ApiError::NotFound)?;

    let update_rows = sqlx::query(&format!(
        "SELECT {UPDATE_COLS} \
         FROM incident_updates \
         WHERE organization_id = $1 AND incident_id = $2 \
         ORDER BY created_at ASC, id ASC"
    ))
    .bind(ctx.org_id)
    .bind(incident_id)
    .fetch_all(&mut *tx)
    .await
    .map_err(|e| internal("list incident updates", e))?;

    tx.commit().await.map_err(|e| internal("commit", e))?;

    let updates: Vec<IncidentUpdateView> = update_rows.iter().map(row_to_update_view).collect();
    Ok(Json(IncidentDetailView {
        incident: row_to_view(&row),
        updates,
    }))
}

async fn ack_incident(
    State(state): State<AppState>,
    ctx: AuthContext,
    Path((_org, incident_raw)): Path<(String, String)>,
) -> Result<Json<IncidentView>, ApiError> {
    if !can(ctx.role, Action::IncidentAck, Env::Development) {
        return Err(ApiError::Forbidden);
    }
    let incident_id = parse_incident_id(&incident_raw)?;
    let mut tx = with_org(&state.db, Some(ctx.org_id), Some(ctx.user_id))
        .await
        .map_err(|e| internal("begin", e))?;

    let row = sqlx::query(&format!(
        "SELECT {INCIDENT_COLS} FROM incidents WHERE organization_id = $1 AND id = $2 FOR UPDATE"
    ))
    .bind(ctx.org_id)
    .bind(incident_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|e| internal("lock incident", e))?
    .ok_or(ApiError::NotFound)?;

    let current_status: String = row.get("status");
    match current_status.as_str() {
        "resolved" => Err(ApiError::Conflict(
            "resolved incident cannot be acknowledged".to_string(),
        )),
        "acknowledged" => {
            tx.commit().await.map_err(|e| internal("commit", e))?;
            Ok(Json(row_to_view(&row)))
        }
        "open" => {
            let updated = sqlx::query(&format!(
                "UPDATE incidents \
                 SET status = 'acknowledged', acknowledged_at = now(), acknowledged_by = $3 \
                 WHERE organization_id = $1 AND id = $2 \
                 RETURNING {INCIDENT_COLS}"
            ))
            .bind(ctx.org_id)
            .bind(incident_id)
            .bind(ctx.user_id)
            .fetch_one(&mut *tx)
            .await
            .map_err(|e| internal("ack incident", e))?;

            let monitor_id: Uuid = updated.get("monitor_id");
            let env_raw: String = sqlx::query_scalar(
                "SELECT environment FROM monitors WHERE organization_id = $1 AND id = $2",
            )
            .bind(ctx.org_id)
            .bind(monitor_id)
            .fetch_one(&mut *tx)
            .await
            .map_err(|e| internal("fetch monitor environment", e))?;
            let env: Env = env_raw.parse().map_err(|_| {
                tracing::error!("unknown environment value in monitors");
                ApiError::Internal
            })?;

            emit_event(
                &mut tx,
                ctx.org_id,
                env,
                "incident.acknowledged",
                json!({
                    "incident_id": incident_id,
                    "monitor_id": monitor_id,
                    "acknowledged_by": ctx.user_id,
                }),
            )
            .await
            .map_err(|e| internal("emit incident.acknowledged", e))?;

            tx.commit().await.map_err(|e| internal("commit", e))?;
            Ok(Json(row_to_view(&updated)))
        }
        _ => {
            tracing::error!("unknown incident status: {current_status}");
            Err(ApiError::Internal)
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CreateUpdate {
    message: String,
    is_public: Option<bool>,
}

async fn post_update(
    State(state): State<AppState>,
    ctx: AuthContext,
    Path((_org, incident_raw)): Path<(String, String)>,
    ApiJson(body): ApiJson<CreateUpdate>,
) -> Result<(StatusCode, Json<IncidentUpdateView>), ApiError> {
    if !can(ctx.role, Action::IncidentAck, Env::Development) {
        return Err(ApiError::Forbidden);
    }
    let incident_id = parse_incident_id(&incident_raw)?;
    let message = body.message.trim();
    let char_count = message.chars().count();
    if !(1..=2000).contains(&char_count) {
        return Err(ApiError::BadRequest(
            "message must be 1-2000 characters".to_string(),
        ));
    }
    let is_public = body.is_public.unwrap_or(true);

    let mut tx = with_org(&state.db, Some(ctx.org_id), Some(ctx.user_id))
        .await
        .map_err(|e| internal("begin", e))?;

    let incident_meta: Option<(Uuid, String)> = sqlx::query_as(
        "SELECT i.monitor_id, m.environment \
         FROM incidents i \
         JOIN monitors m ON m.id = i.monitor_id \
         WHERE i.organization_id = $1 AND i.id = $2",
    )
    .bind(ctx.org_id)
    .bind(incident_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|e| internal("check incident", e))?;
    let Some((monitor_id, env_raw)) = incident_meta else {
        return Err(ApiError::NotFound);
    };
    let env: Env = env_raw.parse().map_err(|_| {
        tracing::error!("unknown environment value in monitors");
        ApiError::Internal
    })?;

    let row = sqlx::query(&format!(
        "INSERT INTO incident_updates (incident_id, organization_id, author_id, message, is_public) \
         VALUES ($1, $2, $3, $4, $5) \
         RETURNING {UPDATE_COLS}"
    ))
    .bind(incident_id)
    .bind(ctx.org_id)
    .bind(ctx.user_id)
    .bind(message)
    .bind(is_public)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| internal("insert incident update", e))?;

    let update_id: Uuid = row.get("id");
    emit_event(
        &mut tx,
        ctx.org_id,
        env,
        "incident.updated",
        json!({
            "incident_id": incident_id,
            "monitor_id": monitor_id,
            "update_id": update_id,
            "author_id": ctx.user_id,
            "message": message,
            "is_public": is_public,
        }),
    )
    .await
    .map_err(|e| internal("emit incident.updated", e))?;

    tx.commit().await.map_err(|e| internal("commit", e))?;
    Ok((StatusCode::CREATED, Json(row_to_update_view(&row))))
}
