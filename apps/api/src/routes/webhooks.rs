use axum::{
    body::Bytes,
    extract::{Path, State},
    http::StatusCode,
    routing::{get, post},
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
    rbac::{can, Action, Env},
    ssrf::{parse_target, resolve_checked, SsrfError},
    webhook_crypto, ApiError, AppState,
};

pub fn router() -> Router<AppState> {
    Router::new()
        .route(
            "/api/v1/orgs/{org_id}/webhooks",
            get(list_webhooks).post(create_webhook),
        )
        .route(
            "/api/v1/orgs/{org_id}/webhooks/{endpoint_id}",
            axum::routing::patch(patch_webhook).delete(delete_webhook),
        )
        .route(
            "/api/v1/orgs/{org_id}/webhooks/{endpoint_id}/rotate-secret",
            post(rotate_secret),
        )
        .route(
            "/api/v1/orgs/{org_id}/webhooks/{endpoint_id}/test",
            post(test_webhook),
        )
}

const MAX_CURSOR_MICROS: i64 = 253_402_300_799_000_000;

const VALID_EVENTS: &[&str] = &[
    "incident.opened",
    "incident.acknowledged",
    "incident.updated",
    "incident.resolved",
    "monitor.degraded",
    "cert.expiring",
    "webhook.test",
];

const WEBHOOK_COLS: &str = "id, organization_id, environment, url, subscribed_events, status, \
    consecutive_dlq_count, \
    to_char(last_dlq_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') AS last_dlq_at, \
    to_char(secret_grace_until AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') AS secret_grace_until, \
    to_char(created_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') AS created_at, \
    to_char(updated_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') AS updated_at";

#[derive(Debug, Serialize)]
struct WebhookView {
    id: Uuid,
    organization_id: Uuid,
    environment: String,
    url: String,
    subscribed_events: Vec<String>,
    status: String,
    consecutive_dlq_count: i32,
    last_dlq_at: Option<String>,
    secret_grace_until: Option<String>,
    created_at: String,
    updated_at: String,
}

#[derive(Debug, Serialize)]
struct WebhookCreatedView {
    #[serde(flatten)]
    endpoint: WebhookView,
    secret: String,
}

fn row_to_view(r: &sqlx::postgres::PgRow) -> WebhookView {
    WebhookView {
        id: r.get("id"),
        organization_id: r.get("organization_id"),
        environment: r.get("environment"),
        url: r.get("url"),
        subscribed_events: r.get("subscribed_events"),
        status: r.get("status"),
        consecutive_dlq_count: r.get("consecutive_dlq_count"),
        last_dlq_at: r.get("last_dlq_at"),
        secret_grace_until: r.get("secret_grace_until"),
        created_at: r.get("created_at"),
        updated_at: r.get("updated_at"),
    }
}

fn parse_endpoint_id(raw: &str) -> Result<Uuid, ApiError> {
    Uuid::parse_str(raw).map_err(|_| ApiError::BadRequest("invalid webhook endpoint id".to_string()))
}

fn validate_events(events: &[String]) -> Result<(), ApiError> {
    if events.is_empty() {
        return Err(ApiError::BadRequest(
            "subscribed_events must not be empty".to_string(),
        ));
    }
    for ev in events {
        if !VALID_EVENTS.contains(&ev.as_str()) {
            return Err(ApiError::BadRequest(format!(
                "unknown event type: {ev}"
            )));
        }
    }
    Ok(())
}

async fn validate_and_check_url(state: &AppState, raw_url: &str) -> Result<url::Url, ApiError> {
    let url = parse_target(raw_url).map_err(|e| ApiError::BadRequest(e.to_string()))?;
    match resolve_checked(&*state.resolver, &url, &state.ssrf).await {
        Ok(_) => Ok(url),
        // DNS resolution failures (e.g. NXDOMAIN) are tolerated at config time.
        Err(SsrfError::Resolve(_) | SsrfError::NoAddresses) => Ok(url),
        Err(e) => Err(ApiError::BadRequest(e.to_string())),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CreateWebhook {
    environment: Env,
    url: String,
    subscribed_events: Vec<String>,
}

async fn create_webhook(
    State(state): State<AppState>,
    ctx: AuthContext,
    ApiJson(body): ApiJson<CreateWebhook>,
) -> Result<(StatusCode, Json<WebhookCreatedView>), ApiError> {
    if !can(ctx.role, Action::WebhookWrite, body.environment) {
        return Err(ApiError::Forbidden);
    }
    validate_events(&body.subscribed_events)?;
    let url = validate_and_check_url(&state, &body.url).await?;

    let secret = webhook_crypto::generate_secret();
    let secret_encrypted = state.header_cipher.encrypt_secret(&secret).map_err(|e| {
        tracing::error!(error = %e, "encrypt webhook secret");
        ApiError::Internal
    })?;

    let max_webhooks: i64 = std::env::var("MAX_WEBHOOKS_PER_ORG")
        .ok()
        .and_then(|v| v.trim().parse::<i64>().ok())
        .filter(|&v| v > 0)
        .unwrap_or(10);

    let mut tx = with_org(&state.db, Some(ctx.org_id), Some(ctx.user_id))
        .await
        .map_err(|e| internal("begin", e))?;
    lock_org(&mut tx, ctx.org_id, "FOR UPDATE").await?;
    let existing_webhooks: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM webhook_endpoints WHERE organization_id = $1",
    )
    .bind(ctx.org_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| internal("count webhooks", e))?;
    if existing_webhooks >= max_webhooks {
        return Err(ApiError::UnprocessableEntity(format!(
            "webhook quota exceeded (max {max_webhooks} per organization)"
        )));
    }

    let row = sqlx::query(&format!(
        "INSERT INTO webhook_endpoints ( \
            organization_id, environment, url, subscribed_events, secret_encrypted \
         ) VALUES ($1, $2, $3, $4, $5) \
         RETURNING {WEBHOOK_COLS}"
    ))
    .bind(ctx.org_id)
    .bind(body.environment.to_string())
    .bind(url.as_str())
    .bind(&body.subscribed_events)
    .bind(secret_encrypted)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| internal("insert webhook_endpoint", e))?;

    let endpoint = row_to_view(&row);
    append_audit(
        &mut tx,
        AuditEntry {
            organization_id: ctx.org_id,
            actor_id: Some(ctx.user_id),
            actor_type: "user",
            action: "CREATE",
            resource_type: "webhook_endpoint",
            resource_id: endpoint.id.to_string(),
            ip_address: None,
            before_state: None,
            after_state: serde_json::to_value(&endpoint).ok(),
        },
    )
    .await
    .map_err(|e| internal("audit webhook create", e))?;

    tx.commit().await.map_err(|e| internal("commit", e))?;

    Ok((
        StatusCode::CREATED,
        Json(WebhookCreatedView { endpoint, secret }),
    ))
}

#[derive(Deserialize)]
struct ListParams {
    environment: Option<Env>,
    status: Option<String>,
    cursor: Option<String>,
    limit: Option<i64>,
}

async fn list_webhooks(
    State(state): State<AppState>,
    ctx: AuthContext,
    ApiQuery(p): ApiQuery<ListParams>,
) -> Result<Json<Value>, ApiError> {
    let limit = clamp_limit(p.limit);
    if let Some(ref s) = p.status {
        if !matches!(s.as_str(), "active" | "paused" | "auto_disabled") {
            return Err(ApiError::BadRequest("invalid status filter".to_string()));
        }
    }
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
        "SELECT {WEBHOOK_COLS}, \
                (extract(epoch FROM created_at) * 1000000)::bigint AS micros \
         FROM webhook_endpoints \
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
    .bind(p.status)
    .bind(after.map(|a| a.0))
    .bind(after.map(|a| a.1))
    .bind(limit + 1)
    .fetch_all(&mut *tx)
    .await
    .map_err(|e| internal("list webhooks", e))?;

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
    let items: Vec<WebhookView> = page.iter().map(row_to_view).collect();
    Ok(Json(json!({ "items": items, "next_cursor": next_cursor })))
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum PatchWebhookStatus {
    Active,
    Paused,
}

impl PatchWebhookStatus {
    fn as_str(&self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Paused => "paused",
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PatchWebhook {
    url: Option<String>,
    subscribed_events: Option<Vec<String>>,
    status: Option<PatchWebhookStatus>,
}

async fn patch_webhook(
    State(state): State<AppState>,
    ctx: AuthContext,
    Path((_org, endpoint_raw)): Path<(String, String)>,
    ApiJson(body): ApiJson<PatchWebhook>,
) -> Result<Json<WebhookView>, ApiError> {
    let endpoint_id = parse_endpoint_id(&endpoint_raw)?;

    if let Some(ref events) = body.subscribed_events {
        validate_events(events)?;
    }
    let validated_url = match body.url {
        Some(ref raw) => Some(validate_and_check_url(&state, raw).await?),
        None => None,
    };

    let mut tx = with_org(&state.db, Some(ctx.org_id), Some(ctx.user_id))
        .await
        .map_err(|e| internal("begin", e))?;

    let stored = sqlx::query(&format!(
        "SELECT {WEBHOOK_COLS} \
         FROM webhook_endpoints \
         WHERE organization_id = $1 AND id = $2 \
         FOR UPDATE"
    ))
    .bind(ctx.org_id)
    .bind(endpoint_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|e| internal("lock webhook_endpoint", e))?
    .ok_or(ApiError::NotFound)?;

    let before_view = row_to_view(&stored);

    let stored_env_raw: String = stored.get("environment");
    let stored_env: Env = stored_env_raw.parse().map_err(|_| {
        tracing::error!("unknown environment value in webhook_endpoints");
        ApiError::Internal
    })?;
    if !can(ctx.role, Action::WebhookWrite, stored_env) {
        return Err(ApiError::Forbidden);
    }

    let stored_status: String = stored.get("status");
    let stored_dlq: i32 = stored.get("consecutive_dlq_count");

    let (new_status, new_dlq) = match body.status {
        Some(PatchWebhookStatus::Active) => {
            let dlq = if stored_status == "auto_disabled" {
                0
            } else {
                stored_dlq
            };
            ("active".to_string(), dlq)
        }
        Some(PatchWebhookStatus::Paused) => (PatchWebhookStatus::Paused.as_str().to_string(), stored_dlq),
        None => (stored_status, stored_dlq),
    };

    let row = sqlx::query(&format!(
        "UPDATE webhook_endpoints SET \
            url = COALESCE($3, url), \
            subscribed_events = COALESCE($4, subscribed_events), \
            status = $5, \
            consecutive_dlq_count = $6, \
            updated_at = now() \
         WHERE organization_id = $1 AND id = $2 \
         RETURNING {WEBHOOK_COLS}"
    ))
    .bind(ctx.org_id)
    .bind(endpoint_id)
    .bind(validated_url.as_ref().map(|u| u.as_str()))
    .bind(&body.subscribed_events)
    .bind(&new_status)
    .bind(new_dlq)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| internal("update webhook_endpoint", e))?;

    let after_view = row_to_view(&row);
    append_audit(
        &mut tx,
        AuditEntry {
            organization_id: ctx.org_id,
            actor_id: Some(ctx.user_id),
            actor_type: "user",
            action: "UPDATE",
            resource_type: "webhook_endpoint",
            resource_id: endpoint_id.to_string(),
            ip_address: None,
            before_state: serde_json::to_value(&before_view).ok(),
            after_state: serde_json::to_value(&after_view).ok(),
        },
    )
    .await
    .map_err(|e| internal("audit webhook update", e))?;

    tx.commit().await.map_err(|e| internal("commit", e))?;
    Ok(Json(after_view))
}

async fn delete_webhook(
    State(state): State<AppState>,
    ctx: AuthContext,
    Path((_org, endpoint_raw)): Path<(String, String)>,
) -> Result<StatusCode, ApiError> {
    let endpoint_id = parse_endpoint_id(&endpoint_raw)?;
    let mut tx = with_org(&state.db, Some(ctx.org_id), Some(ctx.user_id))
        .await
        .map_err(|e| internal("begin", e))?;

    let stored = sqlx::query(&format!(
        "SELECT {WEBHOOK_COLS} FROM webhook_endpoints WHERE organization_id = $1 AND id = $2 FOR UPDATE"
    ))
    .bind(ctx.org_id)
    .bind(endpoint_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|e| internal("lock webhook_endpoint", e))?
    .ok_or(ApiError::NotFound)?;

    let before_view = row_to_view(&stored);
    let stored_env: Env = before_view.environment.parse().map_err(|_| {
        tracing::error!("unknown environment value in webhook_endpoints");
        ApiError::Internal
    })?;
    if !can(ctx.role, Action::WebhookWrite, stored_env) {
        return Err(ApiError::Forbidden);
    }

    sqlx::query("DELETE FROM webhook_endpoints WHERE organization_id = $1 AND id = $2")
        .bind(ctx.org_id)
        .bind(endpoint_id)
        .execute(&mut *tx)
        .await
        .map_err(|e| internal("delete webhook_endpoint", e))?;

    append_audit(
        &mut tx,
        AuditEntry {
            organization_id: ctx.org_id,
            actor_id: Some(ctx.user_id),
            actor_type: "user",
            action: "DELETE",
            resource_type: "webhook_endpoint",
            resource_id: endpoint_id.to_string(),
            ip_address: None,
            before_state: serde_json::to_value(&before_view).ok(),
            after_state: None,
        },
    )
    .await
    .map_err(|e| internal("audit webhook delete", e))?;

    tx.commit().await.map_err(|e| internal("commit", e))?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RotateSecretBody {
    grace_hours: Option<i64>,
}

async fn rotate_secret(
    State(state): State<AppState>,
    ctx: AuthContext,
    Path((_org, endpoint_raw)): Path<(String, String)>,
    body: Bytes,
) -> Result<Json<Value>, ApiError> {
    let endpoint_id = parse_endpoint_id(&endpoint_raw)?;
    let grace_hours = if body.is_empty() {
        24
    } else {
        let parsed: RotateSecretBody = serde_json::from_slice(&body)
            .map_err(|e| ApiError::BadRequest(format!("invalid request body: {e}")))?;
        parsed.grace_hours.unwrap_or(24)
    };
    if !(1..=168).contains(&grace_hours) {
        return Err(ApiError::BadRequest(
            "grace_hours must be between 1 and 168".to_string(),
        ));
    }

    let mut tx = with_org(&state.db, Some(ctx.org_id), Some(ctx.user_id))
        .await
        .map_err(|e| internal("begin", e))?;

    let stored = sqlx::query(
        "SELECT environment, secret_encrypted, \
                to_char(secret_grace_until AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') AS secret_grace_until \
         FROM webhook_endpoints \
         WHERE organization_id = $1 AND id = $2 \
         FOR UPDATE",
    )
    .bind(ctx.org_id)
    .bind(endpoint_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|e| internal("lock webhook_endpoint", e))?
    .ok_or(ApiError::NotFound)?;

    let stored_env_raw: String = stored.get("environment");
    let stored_env: Env = stored_env_raw.parse().map_err(|_| {
        tracing::error!("unknown environment value in webhook_endpoints");
        ApiError::Internal
    })?;
    if !can(ctx.role, Action::WebhookSecret, stored_env) {
        return Err(ApiError::Forbidden);
    }

    let prev_grace_until: Option<String> = stored.get("secret_grace_until");
    let prev_encrypted: Vec<u8> = stored.get("secret_encrypted");
    let new_secret = webhook_crypto::generate_secret();
    let new_encrypted = state
        .header_cipher
        .encrypt_secret(&new_secret)
        .map_err(|e| {
            tracing::error!(error = %e, "encrypt rotated webhook secret");
            ApiError::Internal
        })?;

    let grace_until: String = sqlx::query_scalar(
        "UPDATE webhook_endpoints SET \
            previous_secret_encrypted = $3, \
            secret_encrypted = $4, \
            secret_grace_until = now() + make_interval(hours => $5), \
            updated_at = now() \
         WHERE organization_id = $1 AND id = $2 \
         RETURNING to_char(secret_grace_until AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"')",
    )
    .bind(ctx.org_id)
    .bind(endpoint_id)
    .bind(prev_encrypted)
    .bind(new_encrypted)
    .bind(grace_hours as i32)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| internal("rotate webhook secret", e))?;

    append_audit(
        &mut tx,
        AuditEntry {
            organization_id: ctx.org_id,
            actor_id: Some(ctx.user_id),
            actor_type: "user",
            action: "ROTATE_SECRET",
            resource_type: "webhook_endpoint",
            resource_id: endpoint_id.to_string(),
            ip_address: None,
            before_state: Some(json!({ "secret_grace_until": prev_grace_until })),
            after_state: Some(json!({ "secret_grace_until": grace_until })),
        },
    )
    .await
    .map_err(|e| internal("audit webhook rotate_secret", e))?;

    tx.commit().await.map_err(|e| internal("commit", e))?;

    Ok(Json(json!({
        "secret": new_secret,
        "secret_grace_until": grace_until,
    })))
}

async fn test_webhook(
    State(state): State<AppState>,
    ctx: AuthContext,
    Path((_org, endpoint_raw)): Path<(String, String)>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let endpoint_id = parse_endpoint_id(&endpoint_raw)?;
    let mut tx = with_org(&state.db, Some(ctx.org_id), Some(ctx.user_id))
        .await
        .map_err(|e| internal("begin", e))?;

    let stored_env_raw: String = sqlx::query_scalar(
        "SELECT environment FROM webhook_endpoints WHERE organization_id = $1 AND id = $2 FOR UPDATE",
    )
    .bind(ctx.org_id)
    .bind(endpoint_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|e| internal("lock webhook_endpoint", e))?
    .ok_or(ApiError::NotFound)?;

    let stored_env: Env = stored_env_raw.parse().map_err(|_| {
        tracing::error!("unknown environment value in webhook_endpoints");
        ApiError::Internal
    })?;
    if !can(ctx.role, Action::WebhookWrite, stored_env) {
        return Err(ApiError::Forbidden);
    }

    let payload = json!({
        "type": "webhook.test",
        "organization_id": ctx.org_id,
        "environment": stored_env_raw,
        "endpoint_id": endpoint_id,
    });

    let event_id: Uuid = sqlx::query_scalar(
        "INSERT INTO webhook_events (organization_id, environment, type, payload) \
         VALUES ($1, $2, 'webhook.test', $3) \
         RETURNING id",
    )
    .bind(ctx.org_id)
    .bind(&stored_env_raw)
    .bind(&payload)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| internal("insert test webhook_event", e))?;

    let delivery_id: Uuid = sqlx::query_scalar(
        "INSERT INTO webhook_deliveries (organization_id, event_id, endpoint_id, status) \
         VALUES ($1, $2, $3, 'pending') \
         RETURNING id",
    )
    .bind(ctx.org_id)
    .bind(event_id)
    .bind(endpoint_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| internal("insert test webhook_delivery", e))?;

    tx.commit().await.map_err(|e| internal("commit", e))?;

    Ok((
        StatusCode::ACCEPTED,
        Json(json!({
            "event_id": event_id,
            "delivery_id": delivery_id,
        })),
    ))
}
