use axum::{
    extract::State,
    http::StatusCode,
    routing::{get, patch},
    Json, Router,
};
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::Row;
use uuid::Uuid;

use crate::{
    auth::{AuthContext, AuthUser},
    db::with_org,
    extract::{clamp_limit, decode_cursor, encode_cursor, ApiJson, ApiQuery},
    rbac::{can, Action, Env},
    ApiError, AppState,
};

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/api/v1/orgs", get(list_orgs).post(create_org))
        .route("/api/v1/orgs/{org_id}", patch(update_org).delete(delete_org))
}

/// Maps an unexpected database error: transient lock contention becomes a
/// retryable 503, everything else a logged 500.
pub(crate) fn internal(what: &'static str, e: sqlx::Error) -> ApiError {
    if let Some(retry) = crate::error::contention(&e) {
        tracing::warn!(error = %e, "{what}: lock contention");
        return retry;
    }
    tracing::error!(error = %e, "{what}");
    ApiError::Internal
}

#[derive(Deserialize)]
struct CreateOrg {
    name: String,
    slug: String,
}

fn valid_slug(s: &str) -> bool {
    (3..=40).contains(&s.len())
        && s.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

const MAX_CURSOR_MICROS: i64 = 253_402_300_799_000_000;

const ORG_COLS: &str = "o.id, o.name, o.slug, o.status_page_enabled, \
    to_char(o.created_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') AS created_at";

async fn create_org(
    State(state): State<AppState>,
    user: AuthUser,
    ApiJson(body): ApiJson<CreateOrg>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let name = body.name.trim();
    if name.is_empty() || name.chars().count() > 100 {
        return Err(ApiError::BadRequest("name must be 1-100 characters".to_string()));
    }
    if !valid_slug(&body.slug) {
        return Err(ApiError::BadRequest(
            "slug must match ^[a-z0-9-]{3,40}$".to_string(),
        ));
    }

    let max_orgs: i64 = std::env::var("MAX_ORGS_PER_USER")
        .ok()
        .and_then(|v| v.trim().parse::<i64>().ok())
        .filter(|&v| v > 0)
        .unwrap_or(3);

    // The id is generated here so the transaction's RLS context can name the new
    // org before it exists (RETURNING on insert would fail the SELECT policy,
    // since no membership row exists yet).
    let org_id = Uuid::new_v4();
    let mut tx = with_org(&state.db, Some(org_id), Some(user.user_id))
        .await
        .map_err(|e| internal("begin", e))?;
    let existing_orgs: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM organization_members WHERE user_id = $1",
    )
    .bind(user.user_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| internal("count user organizations", e))?;
    if existing_orgs >= max_orgs {
        return Err(ApiError::UnprocessableEntity(format!(
            "organization quota exceeded (max {max_orgs} per user)"
        )));
    }
    sqlx::query("INSERT INTO organizations (id, name, slug) VALUES ($1, $2, $3)")
        .bind(org_id)
        .bind(name)
        .bind(&body.slug)
        .execute(&mut *tx)
        .await
        .map_err(|e| match e.as_database_error() {
            Some(d) if d.is_unique_violation() => {
                ApiError::Conflict("organization slug already taken".to_string())
            }
            _ => internal("insert organization", e),
        })?;
    sqlx::query(
        "INSERT INTO organization_members (organization_id, user_id, role) VALUES ($1, $2, 'owner')",
    )
    .bind(org_id)
    .bind(user.user_id)
    .execute(&mut *tx)
    .await
    .map_err(|e| internal("insert owner membership", e))?;
    let row = sqlx::query(&format!("SELECT {ORG_COLS} FROM organizations o WHERE o.id = $1"))
        .bind(org_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(|e| internal("read organization", e))?;
    tx.commit().await.map_err(|e| internal("commit", e))?;

    Ok((StatusCode::CREATED, Json(org_json(&row, Some("owner")))))
}

fn org_json(row: &sqlx::postgres::PgRow, role: Option<&str>) -> Value {
    let mut v = json!({
        "id": row.get::<Uuid, _>("id"),
        "name": row.get::<String, _>("name"),
        "slug": row.get::<String, _>("slug"),
        "status_page_enabled": row.get::<bool, _>("status_page_enabled"),
        "created_at": row.get::<String, _>("created_at"),
    });
    if let Some(r) = role {
        v["role"] = json!(r);
    }
    v
}

#[derive(Deserialize)]
struct ListParams {
    limit: Option<i64>,
    cursor: Option<String>,
}

/// Caller's organizations, keyset-paginated on (created_at, id).
async fn list_orgs(
    State(state): State<AppState>,
    user: AuthUser,
    ApiQuery(p): ApiQuery<ListParams>,
) -> Result<Json<Value>, ApiError> {
    let limit = clamp_limit(p.limit);
    // Cursor payload: "<created_at epoch microseconds>.<org uuid>".
    let after: Option<(i64, Uuid)> = match p.cursor.as_deref() {
        None => None,
        Some(c) => {
            let raw = decode_cursor(c)?;
            let bad = || ApiError::BadRequest("invalid cursor".to_string());
            let (micros, id) = raw.split_once('.').ok_or_else(bad)?;
            let micros = micros.parse::<i64>().map_err(|_| bad())?;
            // Bound to years 1970..=9999 so the SQL interval arithmetic cannot overflow.
            if !(0..=MAX_CURSOR_MICROS).contains(&micros) {
                return Err(bad());
            }
            Some((
                micros,
                Uuid::parse_str(id).map_err(|_| bad())?,
            ))
        }
    };

    let mut tx = with_org(&state.db, None, Some(user.user_id))
        .await
        .map_err(|e| internal("begin", e))?;
    let rows = sqlx::query(&format!(
        "SELECT {ORG_COLS}, m.role, \
                (extract(epoch FROM o.created_at) * 1000000)::bigint AS micros \
         FROM organizations o \
         JOIN organization_members m ON m.organization_id = o.id \
         WHERE m.user_id = $1 \
           AND ($2::bigint IS NULL OR \
                (o.created_at, o.id) > (timestamptz 'epoch' + $2::bigint * interval '1 microsecond', $3::uuid)) \
         ORDER BY o.created_at, o.id \
         LIMIT $4"
    ))
    .bind(user.user_id)
    .bind(after.map(|a| a.0))
    .bind(after.map(|a| a.1))
    .bind(limit + 1)
    .fetch_all(&mut *tx)
    .await
    .map_err(|e| internal("list organizations", e))?;
    tx.commit().await.map_err(|e| internal("commit", e))?;

    let has_more = rows.len() as i64 > limit;
    let page = &rows[..rows.len().min(limit as usize)];
    let next_cursor = if has_more {
        page.last().map(|r| {
            encode_cursor(&format!("{}.{}", r.get::<i64, _>("micros"), r.get::<Uuid, _>("id")))
        })
    } else {
        None
    };
    let items: Vec<Value> = page
        .iter()
        .map(|r| org_json(r, Some(r.get::<String, _>("role").as_str())))
        .collect();
    Ok(Json(json!({ "items": items, "next_cursor": next_cursor })))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct UpdateOrg {
    name: Option<String>,
    status_page_enabled: Option<bool>,
}

async fn update_org(
    State(state): State<AppState>,
    ctx: AuthContext,
    ApiJson(body): ApiJson<UpdateOrg>,
) -> Result<Json<Value>, ApiError> {
    if !can(ctx.role, Action::StatusPageConfig, Env::Production) {
        return Err(ApiError::Forbidden);
    }
    let name = match body.name.as_deref() {
        Some(raw) => {
            let trimmed = raw.trim();
            if trimmed.is_empty() || trimmed.chars().count() > 100 {
                return Err(ApiError::BadRequest(
                    "name must be 1-100 characters".to_string(),
                ));
            }
            Some(trimmed.to_string())
        }
        None => None,
    };
    if name.is_none() && body.status_page_enabled.is_none() {
        return Err(ApiError::BadRequest(
            "at least one field must be provided".to_string(),
        ));
    }

    let mut tx = with_org(&state.db, Some(ctx.org_id), Some(ctx.user_id))
        .await
        .map_err(|e| internal("begin", e))?;
    lock_org(&mut tx, ctx.org_id, "FOR UPDATE").await?;
    sqlx::query(
        "UPDATE organizations \
         SET name = COALESCE($2, name), \
             status_page_enabled = COALESCE($3, status_page_enabled) \
         WHERE id = $1",
    )
    .bind(ctx.org_id)
    .bind(name.as_deref())
    .bind(body.status_page_enabled)
    .execute(&mut *tx)
    .await
    .map_err(|e| internal("update organization", e))?;

    let row = sqlx::query(&format!(
        "SELECT {ORG_COLS} FROM organizations o WHERE o.id = $1"
    ))
    .bind(ctx.org_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| internal("read organization", e))?;
    tx.commit().await.map_err(|e| internal("commit", e))?;

    Ok(Json(org_json(&row, Some(&ctx.role.to_string()))))
}

async fn delete_org(
    State(state): State<AppState>,
    ctx: AuthContext,
) -> Result<StatusCode, ApiError> {
    if !can(ctx.role, Action::OrgDelete, Env::Production) {
        return Err(ApiError::Forbidden);
    }
    let mut tx = with_org(&state.db, Some(ctx.org_id), Some(ctx.user_id))
        .await
        .map_err(|e| internal("begin", e))?;
    // Lock the org row first (same order as member writes) so this cannot deadlock
    // against a concurrent member write holding row locks on the org's members.
    lock_org(&mut tx, ctx.org_id, "FOR UPDATE").await?;
    let res = sqlx::query("DELETE FROM organizations WHERE id = $1")
        .bind(ctx.org_id)
        .execute(&mut *tx)
        .await
        .map_err(|e| internal("delete organization", e))?;
    tx.commit().await.map_err(|e| internal("commit", e))?;
    if res.rows_affected() == 0 {
        return Err(ApiError::NotFound);
    }
    Ok(StatusCode::NO_CONTENT)
}

/// Locks the organization row (`FOR SHARE` for member writes, `FOR UPDATE` for org
/// deletion). Every write path takes this lock before any member-row lock, giving a
/// single lock order. A missing/invisible org (e.g. just deleted) is a 404.
pub(crate) async fn lock_org(
    tx: &mut sqlx::PgConnection,
    org_id: Uuid,
    mode: &'static str,
) -> Result<(), ApiError> {
    debug_assert!(mode == "FOR SHARE" || mode == "FOR UPDATE");
    let found: Option<i32> = sqlx::query_scalar(&format!("SELECT 1 FROM organizations WHERE id = $1 {mode}"))
        .bind(org_id)
        .fetch_optional(tx)
        .await
        .map_err(|e| internal("lock organization", e))?;
    found.map(|_| ()).ok_or(ApiError::NotFound)
}
