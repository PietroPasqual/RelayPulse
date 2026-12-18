//! Append-only audit log writer.

use serde_json::Value;
use sqlx::{Postgres, Transaction};
use uuid::Uuid;

pub struct AuditEntry<'a> {
    pub organization_id: Uuid,
    pub actor_id: Option<Uuid>,
    pub actor_type: &'a str,
    pub action: &'a str,
    pub resource_type: &'a str,
    pub resource_id: String,
    pub ip_address: Option<&'a str>,
    pub before_state: Option<Value>,
    pub after_state: Option<Value>,
}

pub async fn append_audit(
    tx: &mut Transaction<'_, Postgres>,
    entry: AuditEntry<'_>,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO audit_logs ( \
            organization_id, actor_id, actor_type, action, \
            resource_type, resource_id, ip_address, before_state, after_state \
         ) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)",
    )
    .bind(entry.organization_id)
    .bind(entry.actor_id)
    .bind(entry.actor_type)
    .bind(entry.action)
    .bind(entry.resource_type)
    .bind(&entry.resource_id)
    .bind(entry.ip_address)
    .bind(entry.before_state)
    .bind(entry.after_state)
    .execute(&mut **tx)
    .await?;
    Ok(())
}
