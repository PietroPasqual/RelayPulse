use axum::{
    extract::{Path, State},
    http::StatusCode,
    routing::{delete, get},
    Json, Router,
};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::Row;
use uuid::Uuid;

use super::orgs::{internal, lock_org};
use crate::{
    audit::{append_audit, AuditEntry},
    auth::AuthContext,
    db::with_org,
    extract::ApiJson,
    rbac::{can, Action, Env},
    ApiError, AppState,
};

pub fn router() -> Router<AppState> {
    Router::new()
        .route(
            "/api/v1/orgs/{org_id}/api-keys",
            get(list_api_keys).post(create_api_key),
        )
        .route(
            "/api/v1/orgs/{org_id}/api-keys/{key_id}",
            delete(revoke_api_key),
        )
}

const API_KEY_COLS: &str = "id, organization_id, environment, name, key_prefix, scopes, created_by, \
    to_char(last_used_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') AS last_used_at, \
    to_char(revoked_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') AS revoked_at, \
    to_char(created_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') AS created_at";

#[derive(Debug, Serialize)]
struct ApiKeyView {
    id: Uuid,
    organization_id: Uuid,
    environment: String,
    name: String,
    key_prefix: String,
    scopes: Vec<String>,
    created_by: Option<Uuid>,
    last_used_at: Option<String>,
    revoked_at: Option<String>,
    created_at: String,
}

#[derive(Debug, Serialize)]
struct CreateApiKeyResponse {
    key: String,
    #[serde(flatten)]
    view: ApiKeyView,
}

fn row_to_view(r: &sqlx::postgres::PgRow) -> ApiKeyView {
    ApiKeyView {
        id: r.get("id"),
        organization_id: r.get("organization_id"),
        environment: r.get("environment"),
        name: r.get("name"),
        key_prefix: r.get("key_prefix"),
        scopes: r.get("scopes"),
        created_by: r.get("created_by"),
        last_used_at: r.get("last_used_at"),
        revoked_at: r.get("revoked_at"),
        created_at: r.get("created_at"),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CreateApiKey {
    name: String,
    environment: Env,
    scopes: Option<Vec<String>>,
}

async fn create_api_key(
    State(state): State<AppState>,
    ctx: AuthContext,
    ApiJson(body): ApiJson<CreateApiKey>,
) -> Result<(StatusCode, Json<CreateApiKeyResponse>), ApiError> {
    let name = body.name.trim();
    if name.is_empty() || name.chars().count() > 100 {
        return Err(ApiError::BadRequest(
            "name must be 1-100 characters".to_string(),
        ));
    }

    let allowed = if can(ctx.role, Action::ApiKeyManageAll, body.environment) {
        true
    } else if can(ctx.role, Action::ApiKeyManageOwn, body.environment) {
        body.environment != Env::Production
    } else {
        false
    };
    if !allowed {
        return Err(ApiError::Forbidden);
    }

    let scopes = body.scopes.unwrap_or_default();

    let mut raw = [0u8; 16];
    rand::rngs::OsRng.fill_bytes(&mut raw);
    let plaintext = format!("rp_live_{}", hex::encode(raw));
    let key_prefix = plaintext[..16].to_string();
    let key_hash = hex::encode(Sha256::digest(plaintext.as_bytes()));

    let mut tx = with_org(&state.db, Some(ctx.org_id), Some(ctx.user_id))
        .await
        .map_err(|e| internal("begin", e))?;
    lock_org(&mut tx, ctx.org_id, "FOR SHARE").await?;

    let row = sqlx::query(&format!(
        "INSERT INTO api_keys ( \
            organization_id, environment, name, key_prefix, key_hash, scopes, created_by \
         ) VALUES ($1, $2, $3, $4, $5, $6, $7) \
         RETURNING {API_KEY_COLS}"
    ))
    .bind(ctx.org_id)
    .bind(body.environment.to_string())
    .bind(name)
    .bind(&key_prefix)
    .bind(&key_hash)
    .bind(&scopes)
    .bind(ctx.user_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| internal("insert api_key", e))?;

    let view = row_to_view(&row);
    append_audit(
        &mut tx,
        AuditEntry {
            organization_id: ctx.org_id,
            actor_id: Some(ctx.user_id),
            actor_type: ctx.actor_type.as_str(),
            action: "CREATE",
            resource_type: "api_key",
            resource_id: view.id.to_string(),
            ip_address: None,
            before_state: None,
            after_state: serde_json::to_value(&view).ok(),
        },
    )
    .await
    .map_err(|e| internal("audit api_key create", e))?;

    tx.commit().await.map_err(|e| internal("commit", e))?;

    Ok((
        StatusCode::CREATED,
        Json(CreateApiKeyResponse {
            key: plaintext,
            view,
        }),
    ))
}

async fn list_api_keys(
    State(state): State<AppState>,
    ctx: AuthContext,
) -> Result<Json<Value>, ApiError> {
    let manage_all = can(ctx.role, Action::ApiKeyManageAll, Env::Production);
    let manage_own = can(ctx.role, Action::ApiKeyManageOwn, Env::Production);
    if !manage_all && !manage_own {
        return Err(ApiError::Forbidden);
    }

    let mut tx = with_org(&state.db, Some(ctx.org_id), Some(ctx.user_id))
        .await
        .map_err(|e| internal("begin", e))?;

    let rows = if manage_all {
        sqlx::query(&format!(
            "SELECT {API_KEY_COLS} FROM api_keys \
             WHERE organization_id = $1 \
             ORDER BY created_at DESC, id DESC"
        ))
        .bind(ctx.org_id)
        .fetch_all(&mut *tx)
        .await
        .map_err(|e| internal("list api_keys", e))?
    } else {
        sqlx::query(&format!(
            "SELECT {API_KEY_COLS} FROM api_keys \
             WHERE organization_id = $1 AND created_by = $2 \
             ORDER BY created_at DESC, id DESC"
        ))
        .bind(ctx.org_id)
        .bind(ctx.user_id)
        .fetch_all(&mut *tx)
        .await
        .map_err(|e| internal("list api_keys", e))?
    };

    tx.commit().await.map_err(|e| internal("commit", e))?;

    let items: Vec<ApiKeyView> = rows.iter().map(row_to_view).collect();
    Ok(Json(json!({ "items": items })))
}

async fn revoke_api_key(
    State(state): State<AppState>,
    ctx: AuthContext,
    Path((_org, key_raw)): Path<(String, String)>,
) -> Result<StatusCode, ApiError> {
    let manage_all = can(ctx.role, Action::ApiKeyManageAll, Env::Production);
    let manage_own = can(ctx.role, Action::ApiKeyManageOwn, Env::Production);
    if !manage_all && !manage_own {
        return Err(ApiError::Forbidden);
    }

    let key_id = Uuid::parse_str(&key_raw)
        .map_err(|_| ApiError::BadRequest("invalid api key id".to_string()))?;

    let mut tx = with_org(&state.db, Some(ctx.org_id), Some(ctx.user_id))
        .await
        .map_err(|e| internal("begin", e))?;

    let stored = sqlx::query(&format!(
        "SELECT {API_KEY_COLS} FROM api_keys \
         WHERE organization_id = $1 AND id = $2 FOR UPDATE"
    ))
    .bind(ctx.org_id)
    .bind(key_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|e| internal("fetch api_key", e))?
    .ok_or(ApiError::NotFound)?;

    let before = row_to_view(&stored);
    if !manage_all && before.created_by != Some(ctx.user_id) {
        return Err(ApiError::Forbidden);
    }

    let updated = sqlx::query(&format!(
        "UPDATE api_keys SET revoked_at = COALESCE(revoked_at, now()) \
         WHERE organization_id = $1 AND id = $2 \
         RETURNING {API_KEY_COLS}"
    ))
    .bind(ctx.org_id)
    .bind(key_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| internal("revoke api_key", e))?;

    let after = row_to_view(&updated);
    append_audit(
        &mut tx,
        AuditEntry {
            organization_id: ctx.org_id,
            actor_id: Some(ctx.user_id),
            actor_type: ctx.actor_type.as_str(),
            action: "REVOKE",
            resource_type: "api_key",
            resource_id: key_id.to_string(),
            ip_address: None,
            before_state: serde_json::to_value(&before).ok(),
            after_state: serde_json::to_value(&after).ok(),
        },
    )
    .await
    .map_err(|e| internal("audit api_key revoke", e))?;

    tx.commit().await.map_err(|e| internal("commit", e))?;

    Ok(StatusCode::NO_CONTENT)
}
