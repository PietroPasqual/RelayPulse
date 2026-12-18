use axum::{
    extract::State,
    routing::get,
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
    extract::{clamp_limit, decode_cursor, encode_cursor, ApiQuery},
    rbac::{can, Action, Env},
    ApiError, AppState,
};

pub fn router() -> Router<AppState> {
    Router::new().route("/api/v1/orgs/{org_id}/audit-logs", get(list_audit_logs))
}

const MAX_CURSOR_MICROS: i64 = 253_402_300_799_000_000;

#[derive(Debug, Serialize)]
struct AuditLogView {
    id: i64,
    organization_id: Uuid,
    actor_id: Option<Uuid>,
    actor_type: String,
    action: String,
    resource_type: String,
    resource_id: String,
    ip_address: Option<String>,
    before_state: Option<Value>,
    after_state: Option<Value>,
    created_at: String,
}

fn row_to_view(r: &sqlx::postgres::PgRow) -> AuditLogView {
    AuditLogView {
        id: r.get("id"),
        organization_id: r.get("organization_id"),
        actor_id: r.get("actor_id"),
        actor_type: r.get("actor_type"),
        action: r.get("action"),
        resource_type: r.get("resource_type"),
        resource_id: r.get("resource_id"),
        ip_address: r.get("ip_address"),
        before_state: r.get("before_state"),
        after_state: r.get("after_state"),
        created_at: r.get("created_at"),
    }
}

#[derive(Deserialize)]
struct ListParams {
    action: Option<String>,
    resource_type: Option<String>,
    cursor: Option<String>,
    limit: Option<i64>,
}

async fn list_audit_logs(
    State(state): State<AppState>,
    ctx: AuthContext,
    ApiQuery(p): ApiQuery<ListParams>,
) -> Result<Json<Value>, ApiError> {
    if !can(ctx.role, Action::AuditRead, Env::Production) {
        return Err(ApiError::Forbidden);
    }

    let limit = clamp_limit(p.limit);
    let action_filter = p.action.filter(|s| !s.is_empty());
    let resource_type_filter = p.resource_type.filter(|s| !s.is_empty());

    let after: Option<(i64, i64)> = match p.cursor.as_deref() {
        None => None,
        Some(c) => {
            let raw = decode_cursor(c)?;
            let bad = || ApiError::BadRequest("invalid cursor".to_string());
            let (micros, id) = raw.split_once('.').ok_or_else(bad)?;
            let micros = micros.parse::<i64>().map_err(|_| bad())?;
            if !(0..=MAX_CURSOR_MICROS).contains(&micros) {
                return Err(bad());
            }
            let id = id.parse::<i64>().map_err(|_| bad())?;
            Some((micros, id))
        }
    };

    let mut tx = with_org(&state.db, Some(ctx.org_id), Some(ctx.user_id))
        .await
        .map_err(|e| internal("begin", e))?;

    let rows = sqlx::query(
        "SELECT id, organization_id, actor_id, actor_type, action, resource_type, resource_id, \
                ip_address, before_state, after_state, \
                to_char(created_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') AS created_at, \
                (extract(epoch FROM created_at) * 1000000)::bigint AS micros \
         FROM audit_logs \
         WHERE organization_id = $1 \
           AND ($2::text IS NULL OR action = $2) \
           AND ($3::text IS NULL OR resource_type = $3) \
           AND ($4::bigint IS NULL OR \
                (created_at, id) < (timestamptz 'epoch' + $4::bigint * interval '1 microsecond', $5::bigint)) \
         ORDER BY created_at DESC, id DESC \
         LIMIT $6",
    )
    .bind(ctx.org_id)
    .bind(action_filter)
    .bind(resource_type_filter)
    .bind(after.map(|a| a.0))
    .bind(after.map(|a| a.1))
    .bind(limit + 1)
    .fetch_all(&mut *tx)
    .await
    .map_err(|e| internal("list audit_logs", e))?;

    tx.commit().await.map_err(|e| internal("commit", e))?;

    let has_more = rows.len() as i64 > limit;
    let page = &rows[..rows.len().min(limit as usize)];
    let next_cursor = if has_more {
        page.last().map(|r| {
            encode_cursor(&format!(
                "{}.{}",
                r.get::<i64, _>("micros"),
                r.get::<i64, _>("id")
            ))
        })
    } else {
        None
    };

    let items: Vec<AuditLogView> = page.iter().map(row_to_view).collect();
    Ok(Json(json!({ "items": items, "next_cursor": next_cursor })))
}
