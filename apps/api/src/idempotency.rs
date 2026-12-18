use axum::http::{HeaderMap, StatusCode};
use serde_json::Value;
use sha2::{Digest, Sha256};
use sqlx::{Postgres, Row, Transaction};
use uuid::Uuid;

use crate::ApiError;

pub const IDEMPOTENCY_HEADER: &str = "idempotency-key";

#[derive(Debug)]
pub enum IdempotencyCheck {
    Miss,
    Hit { status: StatusCode, body: Value },
    Conflict,
}

/// Validates an optional `Idempotency-Key` header (`1..=255` chars when present).
pub fn extract_key(headers: &HeaderMap) -> Result<Option<String>, ApiError> {
    let Some(val) = headers.get(IDEMPOTENCY_HEADER) else {
        return Ok(None);
    };
    let s = val
        .to_str()
        .map_err(|_| ApiError::BadRequest("invalid Idempotency-Key header".to_string()))?;
    if s.is_empty() || s.len() > 255 {
        return Err(ApiError::BadRequest(
            "Idempotency-Key must be between 1 and 255 characters".to_string(),
        ));
    }
    Ok(Some(s.to_string()))
}

/// SHA-256 hex digest of `method || "\n" || path || "\n" || body`.
pub fn hash_request(method: &str, path: &str, body: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(method.as_bytes());
    hasher.update(b"\n");
    hasher.update(path.as_bytes());
    hasher.update(b"\n");
    hasher.update(body);
    hex::encode(hasher.finalize())
}

pub async fn check_existing(
    tx: &mut Transaction<'_, Postgres>,
    org_id: Uuid,
    key: &str,
    request_hash: &str,
) -> Result<IdempotencyCheck, sqlx::Error> {
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext($1), hashtext($2))")
        .bind(org_id.to_string())
        .bind(key)
        .execute(&mut **tx)
        .await?;

    sqlx::query(
        "DELETE FROM idempotency_keys \
         WHERE organization_id = $1 AND key = $2 AND expires_at <= now()",
    )
    .bind(org_id)
    .bind(key)
    .execute(&mut **tx)
    .await?;

    let row = sqlx::query(
        "SELECT request_hash, response_status, response_body \
         FROM idempotency_keys \
         WHERE organization_id = $1 AND key = $2",
    )
    .bind(org_id)
    .bind(key)
    .fetch_optional(&mut **tx)
    .await?;

    let Some(row) = row else {
        return Ok(IdempotencyCheck::Miss);
    };

    let existing_hash: String = row.get("request_hash");
    if existing_hash != request_hash {
        return Ok(IdempotencyCheck::Conflict);
    }

    let status_code: i32 = row.get("response_status");
    let status = u16::try_from(status_code)
        .ok()
        .and_then(|c| StatusCode::from_u16(c).ok())
        .unwrap_or(StatusCode::OK);
    let body: Value = row.get("response_body");

    Ok(IdempotencyCheck::Hit { status, body })
}

pub async fn store_response(
    tx: &mut Transaction<'_, Postgres>,
    org_id: Uuid,
    key: &str,
    request_hash: &str,
    status: StatusCode,
    body: &Value,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO idempotency_keys (organization_id, key, request_hash, response_status, response_body) \
         VALUES ($1, $2, $3, $4, $5)",
    )
    .bind(org_id)
    .bind(key)
    .bind(request_hash)
    .bind(status.as_u16() as i32)
    .bind(body)
    .execute(&mut **tx)
    .await?;
    Ok(())
}
