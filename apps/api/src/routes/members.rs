use axum::{
    extract::{Path, State},
    http::StatusCode,
    routing::{get, patch},
    Json, Router,
};
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::Row;
use uuid::Uuid;

use super::orgs::{internal, lock_org};
use crate::{
    audit::{append_audit, AuditEntry},
    auth::AuthContext,
    db::with_org,
    extract::{clamp_limit, decode_cursor, encode_cursor, ApiJson, ApiQuery},
    rbac::{can, Action, Env, Role},
    ApiError, AppState,
};

pub fn router() -> Router<AppState> {
    Router::new()
        .route(
            "/api/v1/orgs/{org_id}/members",
            get(list_members).post(add_member),
        )
        .route(
            "/api/v1/orgs/{org_id}/members/{user_id}",
            patch(change_role).delete(remove_member),
        )
}

#[derive(Deserialize)]
struct ListParams {
    limit: Option<i64>,
    cursor: Option<String>,
}

async fn list_members(
    State(state): State<AppState>,
    ctx: AuthContext,
    ApiQuery(p): ApiQuery<ListParams>,
) -> Result<Json<Value>, ApiError> {
    let limit = clamp_limit(p.limit);
    // Cursor payload: the last returned user id.
    let after: Option<Uuid> = match p.cursor.as_deref() {
        None => None,
        Some(c) => Some(
            Uuid::parse_str(&decode_cursor(c)?)
                .map_err(|_| ApiError::BadRequest("invalid cursor".to_string()))?,
        ),
    };
    let mut tx = with_org(&state.db, Some(ctx.org_id), Some(ctx.user_id))
        .await
        .map_err(|e| internal("begin", e))?;
    let rows = sqlx::query(
        "SELECT user_id, role, invited_by FROM organization_members \
         WHERE organization_id = $1 AND ($2::uuid IS NULL OR user_id > $2) \
         ORDER BY user_id LIMIT $3",
    )
    .bind(ctx.org_id)
    .bind(after)
    .bind(limit + 1)
    .fetch_all(&mut *tx)
    .await
    .map_err(|e| internal("list members", e))?;
    tx.commit().await.map_err(|e| internal("commit", e))?;

    let has_more = rows.len() as i64 > limit;
    let page = &rows[..rows.len().min(limit as usize)];
    let next_cursor = if has_more {
        page.last().map(|r| encode_cursor(&r.get::<Uuid, _>("user_id").to_string()))
    } else {
        None
    };
    let items: Vec<Value> = page
        .iter()
        .map(|r| {
            json!({
                "user_id": r.get::<Uuid, _>("user_id"),
                "role": r.get::<String, _>("role"),
                "invited_by": r.get::<Option<Uuid>, _>("invited_by"),
            })
        })
        .collect();
    Ok(Json(json!({ "items": items, "next_cursor": next_cursor })))
}

#[derive(Deserialize)]
struct AddMember {
    user_id: Uuid,
    role: String,
}

/// Adds an existing user (by id) to the organization. Only an Owner may grant
/// the owner role. Re-adding an existing member is a 409, not an upsert, so
/// role changes keep going through PATCH.
async fn add_member(
    State(state): State<AppState>,
    ctx: AuthContext,
    Path(_org): Path<String>,
    ApiJson(body): ApiJson<AddMember>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    if !can(ctx.role, Action::MemberManage, Env::Production) {
        return Err(ApiError::Forbidden);
    }
    let new_role: Role = body
        .role
        .parse()
        .map_err(|_| ApiError::BadRequest("unknown role".to_string()))?;
    let actor_is_owner = ctx.role == Role::Owner;
    if !actor_is_owner && new_role == Role::Owner {
        return Err(ApiError::Forbidden);
    }

    let mut tx = with_org(&state.db, Some(ctx.org_id), Some(ctx.user_id))
        .await
        .map_err(|e| internal("begin", e))?;
    lock_org(&mut tx, ctx.org_id, "FOR SHARE").await?;
    if new_role == Role::Owner {
        let owners = lock_owners(&mut tx, ctx.org_id).await?;
        ensure_actor_still_owner(actor_is_owner, &owners, ctx.user_id)?;
    }
    let inserted = sqlx::query(
        "INSERT INTO organization_members (organization_id, user_id, role, invited_by) \
         VALUES ($1, $2, $3, $4) ON CONFLICT (organization_id, user_id) DO NOTHING",
    )
    .bind(ctx.org_id)
    .bind(body.user_id)
    .bind(new_role.to_string())
    .bind(ctx.user_id)
    .execute(&mut *tx)
    .await
    .map_err(map_write_error)?;
    if inserted.rows_affected() == 0 {
        return Err(ApiError::Conflict("user is already a member".to_string()));
    }
    append_audit(
        &mut tx,
        AuditEntry {
            organization_id: ctx.org_id,
            actor_id: Some(ctx.user_id),
            actor_type: ctx.actor_type.as_str(),
            action: "MEMBER_ADD",
            resource_type: "organization_member",
            resource_id: body.user_id.to_string(),
            ip_address: None,
            before_state: None,
            after_state: Some(json!({ "user_id": body.user_id, "role": new_role.to_string() })),
        },
    )
    .await
    .map_err(|e| internal("audit member add", e))?;
    tx.commit().await.map_err(|e| internal("commit", e))?;
    Ok((
        StatusCode::CREATED,
        Json(json!({
            "organization_id": ctx.org_id,
            "user_id": body.user_id,
            "role": new_role.to_string(),
        })),
    ))
}

fn parse_user_id(raw: &str) -> Result<Uuid, ApiError> {
    Uuid::parse_str(raw).map_err(|_| ApiError::BadRequest("invalid user id".to_string()))
}

/// Maps the last-owner trigger (SQLSTATE P0001 / 'last_owner_required') to 409.
fn map_write_error(e: sqlx::Error) -> ApiError {
    if let Some(d) = e.as_database_error() {
        if d.code().as_deref() == Some("P0001") && d.message() == "last_owner_required" {
            return last_owner_conflict();
        }
    }
    internal("member write", e)
}

/// Serializes writers that may change the owner set: locks every owner row of
/// the org in a fixed order (same order the DB trigger uses) before the write.
/// Without this, two concurrent owner demotions each lock their own target row
/// first and then deadlock inside the trigger.
async fn lock_owners(tx: &mut sqlx::PgConnection, org_id: Uuid) -> Result<Vec<Uuid>, ApiError> {
    sqlx::query_scalar(
        "SELECT user_id FROM organization_members \
         WHERE organization_id = $1 AND role = 'owner' ORDER BY user_id FOR UPDATE",
    )
    .bind(org_id)
    .fetch_all(tx)
    .await
    .map_err(|e| internal("lock owners", e))
}

fn last_owner_conflict() -> ApiError {
    ApiError::Conflict("organization must keep at least one owner".to_string())
}

/// The caller's role was read before the owner locks were taken, so a concurrent
/// demotion may have stripped it. If authorization relied on the actor being an
/// owner, re-confirm that against the freshly locked owner set.
fn ensure_actor_still_owner(
    actor_is_owner: bool,
    owners: &[Uuid],
    actor: Uuid,
) -> Result<(), ApiError> {
    if actor_is_owner && !owners.contains(&actor) {
        return Err(ApiError::Forbidden);
    }
    Ok(())
}

/// In-code minimum-owner check on the locked owner set: the target is the only
/// owner and would stop being one. The DB trigger remains the backstop.
fn ensure_not_last_owner(owners: &[Uuid], target: Uuid) -> Result<(), ApiError> {
    if owners.len() <= 1 && owners.contains(&target) {
        return Err(last_owner_conflict());
    }
    Ok(())
}

async fn target_role(state: &AppState, ctx: &AuthContext, user_id: Uuid) -> Result<Role, ApiError> {
    let mut tx = with_org(&state.db, Some(ctx.org_id), Some(ctx.user_id))
        .await
        .map_err(|e| internal("begin", e))?;
    let role: Option<String> = sqlx::query_scalar(
        "SELECT role FROM organization_members WHERE organization_id = $1 AND user_id = $2",
    )
    .bind(ctx.org_id)
    .bind(user_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|e| internal("target lookup", e))?;
    tx.commit().await.map_err(|e| internal("commit", e))?;
    role.ok_or(ApiError::NotFound)?.parse().map_err(|_| {
        tracing::error!("unknown role value in organization_members");
        ApiError::Internal
    })
}

#[derive(Deserialize)]
struct ChangeRole {
    role: String,
}

async fn change_role(
    State(state): State<AppState>,
    ctx: AuthContext,
    Path((_org, user_raw)): Path<(String, String)>,
    ApiJson(body): ApiJson<ChangeRole>,
) -> Result<Json<Value>, ApiError> {
    if !can(ctx.role, Action::MemberManage, Env::Production) {
        return Err(ApiError::Forbidden);
    }
    let target_id = parse_user_id(&user_raw)?;
    let new_role: Role = body
        .role
        .parse()
        .map_err(|_| ApiError::BadRequest("unknown role".to_string()))?;
    let current = target_role(&state, &ctx, target_id).await?;

    // Only an Owner may grant owner, or touch an owner.
    let actor_is_owner = ctx.role == Role::Owner;
    if !actor_is_owner && (new_role == Role::Owner || current == Role::Owner) {
        return Err(ApiError::Forbidden);
    }

    // For non-owners the update itself refuses owner targets, closing the race
    // between the check above and the write.
    let mut tx = with_org(&state.db, Some(ctx.org_id), Some(ctx.user_id))
        .await
        .map_err(|e| internal("begin", e))?;
    lock_org(&mut tx, ctx.org_id, "FOR SHARE").await?;
    let owners = lock_owners(&mut tx, ctx.org_id).await?;
    ensure_actor_still_owner(actor_is_owner, &owners, ctx.user_id)?;
    if new_role != Role::Owner {
        ensure_not_last_owner(&owners, target_id)?;
    }
    let res = sqlx::query(
        "UPDATE organization_members SET role = $3 \
         WHERE organization_id = $1 AND user_id = $2 AND ($4 OR role <> 'owner')",
    )
    .bind(ctx.org_id)
    .bind(target_id)
    .bind(new_role.to_string())
    .bind(actor_is_owner)
    .execute(&mut *tx)
    .await
    .map_err(map_write_error)?;
    if res.rows_affected() == 0 {
        return Err(if actor_is_owner { ApiError::NotFound } else { ApiError::Forbidden });
    }
    append_audit(
        &mut tx,
        AuditEntry {
            organization_id: ctx.org_id,
            actor_id: Some(ctx.user_id),
            actor_type: ctx.actor_type.as_str(),
            action: "ROLE_CHANGE",
            resource_type: "organization_member",
            resource_id: target_id.to_string(),
            ip_address: None,
            before_state: Some(json!({ "user_id": target_id, "role": current.to_string() })),
            after_state: Some(json!({ "user_id": target_id, "role": new_role.to_string() })),
        },
    )
    .await
    .map_err(|e| internal("audit member role_change", e))?;
    tx.commit().await.map_err(|e| internal("commit", e))?;
    Ok(Json(json!({
        "organization_id": ctx.org_id,
        "user_id": target_id,
        "role": new_role.to_string(),
    })))
}

async fn remove_member(
    State(state): State<AppState>,
    ctx: AuthContext,
    Path((_org, user_raw)): Path<(String, String)>,
) -> Result<StatusCode, ApiError> {
    if !can(ctx.role, Action::MemberManage, Env::Production) {
        return Err(ApiError::Forbidden);
    }
    let target_id = parse_user_id(&user_raw)?;
    let current = target_role(&state, &ctx, target_id).await?;
    let actor_is_owner = ctx.role == Role::Owner;
    if !actor_is_owner && current == Role::Owner {
        return Err(ApiError::Forbidden);
    }
    let mut tx = with_org(&state.db, Some(ctx.org_id), Some(ctx.user_id))
        .await
        .map_err(|e| internal("begin", e))?;
    lock_org(&mut tx, ctx.org_id, "FOR SHARE").await?;
    let owners = lock_owners(&mut tx, ctx.org_id).await?;
    ensure_actor_still_owner(actor_is_owner, &owners, ctx.user_id)?;
    ensure_not_last_owner(&owners, target_id)?;
    let res = sqlx::query(
        "DELETE FROM organization_members \
         WHERE organization_id = $1 AND user_id = $2 AND ($3 OR role <> 'owner')",
    )
    .bind(ctx.org_id)
    .bind(target_id)
    .bind(actor_is_owner)
    .execute(&mut *tx)
    .await
    .map_err(map_write_error)?;
    if res.rows_affected() == 0 {
        return Err(if actor_is_owner { ApiError::NotFound } else { ApiError::Forbidden });
    }
    append_audit(
        &mut tx,
        AuditEntry {
            organization_id: ctx.org_id,
            actor_id: Some(ctx.user_id),
            actor_type: ctx.actor_type.as_str(),
            action: "MEMBER_REMOVE",
            resource_type: "organization_member",
            resource_id: target_id.to_string(),
            ip_address: None,
            before_state: Some(json!({ "user_id": target_id, "role": current.to_string() })),
            after_state: None,
        },
    )
    .await
    .map_err(|e| internal("audit member remove", e))?;
    tx.commit().await.map_err(|e| internal("commit", e))?;
    Ok(StatusCode::NO_CONTENT)
}
