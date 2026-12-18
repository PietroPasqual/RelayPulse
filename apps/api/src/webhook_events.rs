use serde_json::{json, Value};
use sqlx::{types::chrono::Utc, Postgres, Transaction};
use uuid::Uuid;

use crate::rbac::Env;

pub const API_VERSION: &str = "2026-01-01";

/// Persists an immutable `webhook_events` record using the standard payload envelope (spec 3.2)
/// and fans out `pending` deliveries to all matching active endpoints in the same transaction.
pub async fn emit_event(
    tx: &mut Transaction<'_, Postgres>,
    org_id: Uuid,
    env: Env,
    event_type: &str,
    data: Value,
) -> Result<Uuid, sqlx::Error> {
    let event_id = Uuid::new_v4();
    let env_str = env.to_string();
    let occurred_at = Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string();

    let payload = json!({
        "event_id": event_id,
        "type": event_type,
        "api_version": API_VERSION,
        "occurred_at": occurred_at,
        "organization_id": org_id,
        "environment": env_str,
        "data": data,
    });

    sqlx::query(
        "INSERT INTO webhook_events (id, organization_id, environment, type, payload)
         VALUES ($1, $2, $3, $4, $5)",
    )
    .bind(event_id)
    .bind(org_id)
    .bind(&env_str)
    .bind(event_type)
    .bind(&payload)
    .execute(&mut **tx)
    .await?;

    sqlx::query(
        "INSERT INTO webhook_deliveries (organization_id, event_id, endpoint_id, status)
         SELECT $1, $2, id, 'pending'
         FROM webhook_endpoints
         WHERE organization_id = $1
           AND environment = $3
           AND status = 'active'
           AND $4 = ANY(subscribed_events)",
    )
    .bind(org_id)
    .bind(event_id)
    .bind(&env_str)
    .bind(event_type)
    .execute(&mut **tx)
    .await?;

    Ok(event_id)
}
