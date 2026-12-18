use sqlx::{Postgres, Transaction};
use uuid::Uuid;

use crate::monitor_state::Transition;

/// Drives incident lifecycle on monitor state transitions inside the worker transaction.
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
            sqlx::query(
                "INSERT INTO incidents (organization_id, monitor_id, status, root_cause)
                 VALUES ($1, $2, 'open', $3)
                 ON CONFLICT (monitor_id) WHERE status IN ('open', 'acknowledged') DO NOTHING",
            )
            .bind(organization_id)
            .bind(monitor_id)
            .bind(root_cause)
            .execute(&mut **tx)
            .await?;
        }
        Transition::Recovered => {
            sqlx::query(
                "UPDATE incidents
                 SET status = 'resolved',
                     resolved_at = now(),
                     mttr_seconds = GREATEST(0, EXTRACT(EPOCH FROM (now() - opened_at))::integer)
                 WHERE monitor_id = $1 AND status IN ('open', 'acknowledged')",
            )
            .bind(monitor_id)
            .execute(&mut **tx)
            .await?;
        }
        Transition::BecameDegraded | Transition::RecoveredFromDegraded | Transition::None => {}
    }

    Ok(())
}
