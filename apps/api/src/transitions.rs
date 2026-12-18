use serde_json::json;
use sqlx::{Postgres, Transaction};
use uuid::Uuid;

use crate::{monitor_state::Transition, rbac::Env, webhook_events::emit_event};

#[derive(sqlx::FromRow)]
struct MonitorMeta {
    environment: String,
    name: String,
    url: String,
}

async fn fetch_monitor_meta(
    tx: &mut Transaction<'_, Postgres>,
    monitor_id: Uuid,
) -> Result<(Env, String, String), sqlx::Error> {
    let meta: MonitorMeta = sqlx::query_as(
        "SELECT environment, name, url FROM monitors WHERE id = $1",
    )
    .bind(monitor_id)
    .fetch_one(&mut **tx)
    .await?;
    let env: Env = meta
        .environment
        .parse()
        .map_err(|e| sqlx::Error::Decode(Box::new(e)))?;
    Ok((env, meta.name, meta.url))
}

/// Drives incident lifecycle and emits webhook events on monitor state transitions inside the worker transaction.
pub async fn handle_transition(
    tx: &mut Transaction<'_, Postgres>,
    monitor_id: Uuid,
    organization_id: Uuid,
    t: &Transition,
    root_cause: Option<&str>,
) -> Result<(), sqlx::Error> {
    if *t != Transition::None {
        tracing::info!(
            monitor_id = %monitor_id,
            organization_id = %organization_id,
            transition = ?t,
            "monitor state transition"
        );
    }

    match t {
        Transition::OpenedDown => {
            let inserted_id: Option<Uuid> = sqlx::query_scalar(
                "INSERT INTO incidents (organization_id, monitor_id, status, root_cause)
                 VALUES ($1, $2, 'open', $3)
                 ON CONFLICT (monitor_id) WHERE status IN ('open', 'acknowledged') DO NOTHING
                 RETURNING id",
            )
            .bind(organization_id)
            .bind(monitor_id)
            .bind(root_cause)
            .fetch_optional(&mut **tx)
            .await?;

            if let Some(incident_id) = inserted_id {
                let (env, monitor_name, target_url) = fetch_monitor_meta(tx, monitor_id).await?;
                emit_event(
                    tx,
                    organization_id,
                    env,
                    "incident.opened",
                    json!({
                        "incident_id": incident_id,
                        "monitor_id": monitor_id,
                        "monitor_name": monitor_name,
                        "target_url": target_url,
                        "root_cause": root_cause,
                    }),
                )
                .await?;
            }
        }
        Transition::Recovered => {
            let resolved: Option<(Uuid, Option<i32>)> = sqlx::query_as(
                "UPDATE incidents
                 SET status = 'resolved',
                     resolved_at = now(),
                     mttr_seconds = GREATEST(0, EXTRACT(EPOCH FROM (now() - opened_at))::integer)
                 WHERE monitor_id = $1 AND status IN ('open', 'acknowledged')
                 RETURNING id, mttr_seconds",
            )
            .bind(monitor_id)
            .fetch_optional(&mut **tx)
            .await?;

            if let Some((incident_id, mttr_seconds)) = resolved {
                let (env, monitor_name, target_url) = fetch_monitor_meta(tx, monitor_id).await?;
                emit_event(
                    tx,
                    organization_id,
                    env,
                    "incident.resolved",
                    json!({
                        "incident_id": incident_id,
                        "monitor_id": monitor_id,
                        "monitor_name": monitor_name,
                        "target_url": target_url,
                        "mttr_seconds": mttr_seconds,
                    }),
                )
                .await?;
            }
        }
        Transition::BecameDegraded => {
            let (env, monitor_name, target_url) = fetch_monitor_meta(tx, monitor_id).await?;
            emit_event(
                tx,
                organization_id,
                env,
                "monitor.degraded",
                json!({
                    "monitor_id": monitor_id,
                    "monitor_name": monitor_name,
                    "target_url": target_url,
                }),
            )
            .await?;
        }
        Transition::RecoveredFromDegraded | Transition::None => {}
    }

    Ok(())
}
