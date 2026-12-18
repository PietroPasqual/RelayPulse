use axum::{
    body::Bytes,
    extract::{OriginalUri, Path, State},
    http::{HeaderMap, StatusCode},
    routing::{get, post},
    Json, Router,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::Row;
use uuid::Uuid;

use super::orgs::internal;
use crate::{
    audit::{append_audit, AuditEntry},
    auth::AuthContext,
    db::with_org,
    extract::{clamp_limit, decode_cursor, encode_cursor, ApiQuery},
    idempotency::{self, IdempotencyCheck},
    rbac::{can, Action, Env},
    ApiError, AppState,
};

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/api/v1/orgs/{org_id}/deliveries", get(list_deliveries))
        .route(
            "/api/v1/orgs/{org_id}/deliveries/bulk-replay",
            post(bulk_replay),
        )
        .route(
            "/api/v1/orgs/{org_id}/deliveries/{delivery_id}",
            get(get_delivery),
        )
        .route(
            "/api/v1/orgs/{org_id}/deliveries/{delivery_id}/replay",
            post(replay_delivery),
        )
}

const MAX_CURSOR_MICROS: i64 = 253_402_300_799_000_000;
const BULK_REPLAY_CAP: i64 = 500;

const DELIVERY_COLS: &str = "d.id, d.organization_id, d.event_id, d.endpoint_id, \
    e.type AS event_type, ep.url AS endpoint_url, \
    d.status, d.attempt_count, \
    to_char(d.next_attempt_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') AS next_attempt_at, \
    d.last_http_status, d.last_latency_ms, d.is_replay, d.replayed_from_id, \
    to_char(d.created_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') AS created_at, \
    to_char(d.updated_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') AS updated_at";

const ATTEMPT_COLS: &str = "id, attempt_number, request_headers, response_status, \
    response_headers, response_body_preview, latency_ms, error_reason, \
    to_char(attempted_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') AS attempted_at";

#[derive(Debug, Serialize)]
struct DeliveryView {
    id: Uuid,
    organization_id: Uuid,
    event_id: Uuid,
    endpoint_id: Uuid,
    event_type: String,
    endpoint_url: String,
    status: String,
    attempt_count: i32,
    next_attempt_at: String,
    last_http_status: Option<i32>,
    last_latency_ms: Option<i32>,
    is_replay: bool,
    replayed_from_id: Option<Uuid>,
    created_at: String,
    updated_at: String,
}

#[derive(Debug, Serialize)]
struct DeliveryEventView {
    id: Uuid,
    #[serde(rename = "type")]
    event_type: String,
    payload: Value,
    created_at: String,
}

#[derive(Debug, Serialize)]
struct DeliveryAttemptView {
    id: i64,
    attempt_number: i32,
    request_headers: Value,
    response_status: Option<i32>,
    response_headers: Option<Value>,
    response_body_preview: Option<String>,
    latency_ms: Option<i32>,
    error_reason: Option<String>,
    attempted_at: String,
}

#[derive(Debug, Serialize)]
struct DeliveryDetailView {
    #[serde(flatten)]
    delivery: DeliveryView,
    event: DeliveryEventView,
    attempts: Vec<DeliveryAttemptView>,
}

fn row_to_delivery_view(r: &sqlx::postgres::PgRow) -> DeliveryView {
    DeliveryView {
        id: r.get("id"),
        organization_id: r.get("organization_id"),
        event_id: r.get("event_id"),
        endpoint_id: r.get("endpoint_id"),
        event_type: r.get("event_type"),
        endpoint_url: r.get("endpoint_url"),
        status: r.get("status"),
        attempt_count: r.get("attempt_count"),
        next_attempt_at: r.get("next_attempt_at"),
        last_http_status: r.get("last_http_status"),
        last_latency_ms: r.get("last_latency_ms"),
        is_replay: r.get("is_replay"),
        replayed_from_id: r.get("replayed_from_id"),
        created_at: r.get("created_at"),
        updated_at: r.get("updated_at"),
    }
}

fn row_to_attempt_view(r: &sqlx::postgres::PgRow) -> DeliveryAttemptView {
    DeliveryAttemptView {
        id: r.get("id"),
        attempt_number: r.get("attempt_number"),
        request_headers: r.get("request_headers"),
        response_status: r.get("response_status"),
        response_headers: r.get("response_headers"),
        response_body_preview: r.get("response_body_preview"),
        latency_ms: r.get("latency_ms"),
        error_reason: r.get("error_reason"),
        attempted_at: r.get("attempted_at"),
    }
}

fn parse_delivery_id(raw: &str) -> Result<Uuid, ApiError> {
    Uuid::parse_str(raw).map_err(|_| ApiError::BadRequest("invalid delivery id".to_string()))
}

#[derive(Deserialize)]
struct ListParams {
    status: Option<String>,
    event_type: Option<String>,
    endpoint_id: Option<String>,
    cursor: Option<String>,
    limit: Option<i64>,
}

async fn list_deliveries(
    State(state): State<AppState>,
    ctx: AuthContext,
    ApiQuery(p): ApiQuery<ListParams>,
) -> Result<Json<Value>, ApiError> {
    if !can(ctx.role, Action::DeliveryInspect, Env::Development) {
        return Err(ApiError::Forbidden);
    }

    let limit = clamp_limit(p.limit);
    let status_filter = match p.status.as_deref() {
        None => None,
        Some(s @ ("pending" | "processing" | "retrying" | "delivered" | "dead_letter")) => {
            Some(s.to_string())
        }
        Some(_) => return Err(ApiError::BadRequest("invalid status filter".to_string())),
    };
    let endpoint_filter = match p.endpoint_id.as_deref() {
        None => None,
        Some(s) => Some(
            Uuid::parse_str(s)
                .map_err(|_| ApiError::BadRequest("invalid endpoint_id filter".to_string()))?,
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
        "SELECT {DELIVERY_COLS}, \
                (extract(epoch FROM d.created_at) * 1000000)::bigint AS micros \
         FROM webhook_deliveries d \
         JOIN webhook_events e ON e.id = d.event_id AND e.organization_id = d.organization_id \
         JOIN webhook_endpoints ep ON ep.id = d.endpoint_id AND ep.organization_id = d.organization_id \
         WHERE d.organization_id = $1 \
           AND ($2::text IS NULL OR d.status = $2) \
           AND ($3::text IS NULL OR e.type = $3) \
           AND ($4::uuid IS NULL OR d.endpoint_id = $4) \
           AND ($5::bigint IS NULL OR \
                (d.created_at, d.id) < (timestamptz 'epoch' + $5::bigint * interval '1 microsecond', $6::uuid)) \
         ORDER BY d.created_at DESC, d.id DESC \
         LIMIT $7"
    ))
    .bind(ctx.org_id)
    .bind(status_filter)
    .bind(p.event_type)
    .bind(endpoint_filter)
    .bind(after.map(|a| a.0))
    .bind(after.map(|a| a.1))
    .bind(limit + 1)
    .fetch_all(&mut *tx)
    .await
    .map_err(|e| internal("list deliveries", e))?;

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
    let items: Vec<DeliveryView> = page.iter().map(row_to_delivery_view).collect();
    Ok(Json(json!({ "items": items, "next_cursor": next_cursor })))
}

async fn get_delivery(
    State(state): State<AppState>,
    ctx: AuthContext,
    Path((_org, delivery_raw)): Path<(String, String)>,
) -> Result<Json<DeliveryDetailView>, ApiError> {
    if !can(ctx.role, Action::DeliveryInspect, Env::Development) {
        return Err(ApiError::Forbidden);
    }
    let delivery_id = parse_delivery_id(&delivery_raw)?;

    let mut tx = with_org(&state.db, Some(ctx.org_id), Some(ctx.user_id))
        .await
        .map_err(|e| internal("begin", e))?;

    let row = sqlx::query(&format!(
        "SELECT {DELIVERY_COLS}, \
                e.payload AS event_payload, \
                to_char(e.created_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') AS event_created_at \
         FROM webhook_deliveries d \
         JOIN webhook_events e ON e.id = d.event_id AND e.organization_id = d.organization_id \
         JOIN webhook_endpoints ep ON ep.id = d.endpoint_id AND ep.organization_id = d.organization_id \
         WHERE d.organization_id = $1 AND d.id = $2"
    ))
    .bind(ctx.org_id)
    .bind(delivery_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|e| internal("get delivery", e))?
    .ok_or(ApiError::NotFound)?;

    let attempt_rows = sqlx::query(&format!(
        "SELECT {ATTEMPT_COLS} \
         FROM webhook_delivery_attempts \
         WHERE organization_id = $1 AND delivery_id = $2 \
         ORDER BY attempt_number ASC, id ASC"
    ))
    .bind(ctx.org_id)
    .bind(delivery_id)
    .fetch_all(&mut *tx)
    .await
    .map_err(|e| internal("list delivery attempts", e))?;

    tx.commit().await.map_err(|e| internal("commit", e))?;

    let delivery = row_to_delivery_view(&row);
    let event = DeliveryEventView {
        id: delivery.event_id,
        event_type: delivery.event_type.clone(),
        payload: row.get("event_payload"),
        created_at: row.get("event_created_at"),
    };
    let attempts = attempt_rows.iter().map(row_to_attempt_view).collect();

    Ok(Json(DeliveryDetailView {
        delivery,
        event,
        attempts,
    }))
}

async fn replay_delivery(
    State(state): State<AppState>,
    ctx: AuthContext,
    headers: HeaderMap,
    OriginalUri(uri): OriginalUri,
    Path((_org, delivery_raw)): Path<(String, String)>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    if !can(ctx.role, Action::DeliveryReplay, Env::Development) {
        return Err(ApiError::Forbidden);
    }
    let idem_key = idempotency::extract_key(&headers)?;
    let delivery_id = parse_delivery_id(&delivery_raw)?;
    let req_hash = idempotency::hash_request("POST", uri.path(), b"");

    let mut tx = with_org(&state.db, Some(ctx.org_id), Some(ctx.user_id))
        .await
        .map_err(|e| internal("begin", e))?;

    if let Some(ref key) = idem_key {
        match idempotency::check_existing(&mut tx, ctx.org_id, key, &req_hash)
            .await
            .map_err(|e| internal("check idempotency", e))?
        {
            IdempotencyCheck::Hit { status, body } => {
                tx.commit().await.map_err(|e| internal("commit", e))?;
                return Ok((status, Json(body)));
            }
            IdempotencyCheck::Conflict => {
                return Err(ApiError::Conflict(
                    "idempotency key reused with different request".to_string(),
                ));
            }
            IdempotencyCheck::Miss => {}
        }
    }

    let orig = sqlx::query(
        "SELECT d.event_id, d.endpoint_id, e.type AS event_type, ep.url AS endpoint_url \
         FROM webhook_deliveries d \
         JOIN webhook_events e ON e.id = d.event_id AND e.organization_id = d.organization_id \
         JOIN webhook_endpoints ep ON ep.id = d.endpoint_id AND ep.organization_id = d.organization_id \
         WHERE d.organization_id = $1 AND d.id = $2",
    )
    .bind(ctx.org_id)
    .bind(delivery_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|e| internal("fetch delivery for replay", e))?
    .ok_or(ApiError::NotFound)?;

    let event_id: Uuid = orig.get("event_id");
    let endpoint_id: Uuid = orig.get("endpoint_id");
    let event_type: String = orig.get("event_type");
    let endpoint_url: String = orig.get("endpoint_url");

    let inserted = sqlx::query(
        "INSERT INTO webhook_deliveries ( \
            organization_id, event_id, endpoint_id, status, is_replay, replayed_from_id \
         ) VALUES ($1, $2, $3, 'pending', true, $4) \
         RETURNING id, organization_id, event_id, endpoint_id, status, attempt_count, \
            to_char(next_attempt_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') AS next_attempt_at, \
            last_http_status, last_latency_ms, is_replay, replayed_from_id, \
            to_char(created_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') AS created_at, \
            to_char(updated_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') AS updated_at",
    )
    .bind(ctx.org_id)
    .bind(event_id)
    .bind(endpoint_id)
    .bind(delivery_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| internal("insert replay delivery", e))?;

    let new_id: Uuid = inserted.get("id");
    append_audit(
        &mut tx,
        AuditEntry {
            organization_id: ctx.org_id,
            actor_id: Some(ctx.user_id),
            actor_type: "user",
            action: "REPLAY",
            resource_type: "webhook_delivery",
            resource_id: new_id.to_string(),
            ip_address: None,
            before_state: None,
            after_state: Some(json!({
                "id": new_id,
                "replayed_from_id": delivery_id,
                "event_id": event_id,
                "endpoint_id": endpoint_id,
                "status": "pending",
            })),
        },
    )
    .await
    .map_err(|e| internal("audit delivery replay", e))?;

    let view = DeliveryView {
        id: new_id,
        organization_id: inserted.get("organization_id"),
        event_id: inserted.get("event_id"),
        endpoint_id: inserted.get("endpoint_id"),
        event_type,
        endpoint_url,
        status: inserted.get("status"),
        attempt_count: inserted.get("attempt_count"),
        next_attempt_at: inserted.get("next_attempt_at"),
        last_http_status: inserted.get("last_http_status"),
        last_latency_ms: inserted.get("last_latency_ms"),
        is_replay: inserted.get("is_replay"),
        replayed_from_id: inserted.get("replayed_from_id"),
        created_at: inserted.get("created_at"),
        updated_at: inserted.get("updated_at"),
    };
    let response_body = serde_json::to_value(&view).map_err(|_| ApiError::Internal)?;

    if let Some(ref key) = idem_key {
        idempotency::store_response(
            &mut tx,
            ctx.org_id,
            key,
            &req_hash,
            StatusCode::ACCEPTED,
            &response_body,
        )
        .await
        .map_err(|e| internal("store idempotency", e))?;
    }

    tx.commit().await.map_err(|e| internal("commit", e))?;

    Ok((StatusCode::ACCEPTED, Json(response_body)))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BulkReplay {
    endpoint_id: Option<Uuid>,
    event_type: Option<String>,
    since_hours: Option<i64>,
}

async fn bulk_replay(
    State(state): State<AppState>,
    ctx: AuthContext,
    headers: HeaderMap,
    OriginalUri(uri): OriginalUri,
    raw_body: Bytes,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    if !can(ctx.role, Action::DeliveryReplay, Env::Development) {
        return Err(ApiError::Forbidden);
    }
    let idem_key = idempotency::extract_key(&headers)?;
    let body: BulkReplay = serde_json::from_slice(&raw_body)
        .map_err(|e| ApiError::BadRequest(format!("invalid request body: {e}")))?;
    if let Some(hours) = body.since_hours {
        if !(1..=720).contains(&hours) {
            return Err(ApiError::BadRequest(
                "since_hours must be between 1 and 720".to_string(),
            ));
        }
    }

    let req_hash = idempotency::hash_request("POST", uri.path(), &raw_body);

    let mut tx = with_org(&state.db, Some(ctx.org_id), Some(ctx.user_id))
        .await
        .map_err(|e| internal("begin", e))?;

    if let Some(ref key) = idem_key {
        match idempotency::check_existing(&mut tx, ctx.org_id, key, &req_hash)
            .await
            .map_err(|e| internal("check idempotency", e))?
        {
            IdempotencyCheck::Hit { status, body } => {
                tx.commit().await.map_err(|e| internal("commit", e))?;
                return Ok((status, Json(body)));
            }
            IdempotencyCheck::Conflict => {
                return Err(ApiError::Conflict(
                    "idempotency key reused with different request".to_string(),
                ));
            }
            IdempotencyCheck::Miss => {}
        }
    }

    let delivery_ids: Vec<Uuid> = sqlx::query_scalar(
        "WITH selected AS ( \
            SELECT d.id, d.event_id, d.endpoint_id \
            FROM webhook_deliveries d \
            JOIN webhook_events e ON e.id = d.event_id AND e.organization_id = d.organization_id \
            WHERE d.organization_id = $1 \
              AND d.status = 'dead_letter' \
              AND ($2::uuid IS NULL OR d.endpoint_id = $2) \
              AND ($3::text IS NULL OR e.type = $3) \
              AND ($4::bigint IS NULL OR d.created_at >= now() - ($4::bigint * interval '1 hour')) \
            ORDER BY d.created_at DESC, d.id DESC \
            LIMIT $5 \
         ) \
         INSERT INTO webhook_deliveries ( \
            organization_id, event_id, endpoint_id, status, is_replay, replayed_from_id \
         ) \
         SELECT $1, event_id, endpoint_id, 'pending', true, id \
         FROM selected \
         RETURNING id",
    )
    .bind(ctx.org_id)
    .bind(body.endpoint_id)
    .bind(body.event_type)
    .bind(body.since_hours)
    .bind(BULK_REPLAY_CAP)
    .fetch_all(&mut *tx)
    .await
    .map_err(|e| internal("bulk replay deliveries", e))?;

    for &id in &delivery_ids {
        append_audit(
            &mut tx,
            AuditEntry {
                organization_id: ctx.org_id,
                actor_id: Some(ctx.user_id),
                actor_type: "user",
                action: "REPLAY",
                resource_type: "webhook_delivery",
                resource_id: id.to_string(),
                ip_address: None,
                before_state: None,
                after_state: Some(json!({ "id": id, "bulk_replay": true })),
            },
        )
        .await
        .map_err(|e| internal("audit bulk replay", e))?;
    }

    let response_body = json!({
        "enqueued_count": delivery_ids.len(),
        "delivery_ids": delivery_ids,
    });

    if let Some(ref key) = idem_key {
        idempotency::store_response(
            &mut tx,
            ctx.org_id,
            key,
            &req_hash,
            StatusCode::ACCEPTED,
            &response_body,
        )
        .await
        .map_err(|e| internal("store idempotency", e))?;
    }

    tx.commit().await.map_err(|e| internal("commit", e))?;

    Ok((StatusCode::ACCEPTED, Json(response_body)))
}
