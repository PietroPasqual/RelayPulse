use std::{
    collections::HashMap,
    sync::{Mutex, OnceLock},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use axum::{
    body::Bytes,
    extract::{Path, Query},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::get,
    Json, Router,
};
use serde::Deserialize;
use serde_json::json;

use crate::{webhook_crypto::verify_signature, ApiError, AppState};

const HMAC_TOLERANCE_SECS: i64 = 300;
const FLAKY_MAP_MAX_ENTRIES: usize = 10_000;
const DEMO_MAX_CONCURRENT: usize = 10;

static FLAKY_ATTEMPTS: OnceLock<Mutex<HashMap<String, u32>>> = OnceLock::new();
static DEMO_SEMAPHORE: OnceLock<tokio::sync::Semaphore> = OnceLock::new();

pub fn router() -> Router<AppState> {
    Router::new().route("/api/demo/receiver/{mode}", get(handle_demo).post(handle_demo))
}

#[derive(Debug, Deserialize)]
struct DemoQuery {
    secret: Option<String>,
}

fn current_unix_timestamp() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}

fn next_flaky_attempt(headers: &HeaderMap) -> u32 {
    let key = headers
        .get("X-RelayPulse-Delivery-Id")
        .or_else(|| headers.get("X-Chaos-Key"))
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("default")
        .to_string();

    let map = FLAKY_ATTEMPTS.get_or_init(|| Mutex::new(HashMap::new()));
    let mut guard = map.lock().unwrap_or_else(|e| e.into_inner());
    if guard.len() > FLAKY_MAP_MAX_ENTRIES {
        guard.clear();
    }
    let count = guard.entry(key).or_insert(0);
    *count += 1;
    *count
}

async fn handle_demo(
    Path(mode): Path<String>,
    Query(query): Query<DemoQuery>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let sem = DEMO_SEMAPHORE.get_or_init(|| tokio::sync::Semaphore::new(DEMO_MAX_CONCURRENT));
    let _permit = sem
        .try_acquire()
        .map_err(|_| ApiError::TooManyRequests("demo receiver busy, retry shortly".to_string()))?;

    match mode.as_str() {
        "healthy" => {
            tokio::time::sleep(Duration::from_millis(80)).await;
            let signature_valid = match query.secret.as_deref() {
                Some(secret) => {
                    let sig_header = headers
                        .get("X-RelayPulse-Signature")
                        .and_then(|v| v.to_str().ok())
                        .ok_or(ApiError::Unauthorized)?;
                    let now = current_unix_timestamp();
                    if !verify_signature(sig_header, secret, &body, now, HMAC_TOLERANCE_SECS) {
                        return Err(ApiError::Unauthorized);
                    }
                    Some(true)
                }
                None => None,
            };
            Ok((
                StatusCode::OK,
                Json(json!({
                    "mode": "healthy",
                    "signature_valid": signature_valid,
                })),
            )
                .into_response())
        }
        "flaky" => {
            let attempt = next_flaky_attempt(&headers);
            if attempt <= 2 {
                Ok((
                    StatusCode::SERVICE_UNAVAILABLE,
                    Json(json!({
                        "mode": "flaky",
                        "attempt": attempt,
                    })),
                )
                    .into_response())
            } else {
                Ok((
                    StatusCode::OK,
                    Json(json!({
                        "mode": "flaky",
                        "attempt": attempt,
                    })),
                )
                    .into_response())
            }
        }
        "slow" => {
            tokio::time::sleep(Duration::from_millis(2500)).await;
            Ok((
                StatusCode::OK,
                Json(json!({
                    "mode": "slow",
                })),
            )
                .into_response())
        }
        "down" => Ok((
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({
                "mode": "down",
            })),
        )
            .into_response()),
        _ => Err(ApiError::NotFound),
    }
}
