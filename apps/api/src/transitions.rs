use sqlx::{Postgres, Transaction};
use uuid::Uuid;

use crate::monitor_state::Transition;

/// Seam for acting on monitor state transitions (incidents, events, notifications).
///
/// Plan 3 fills this seam; here it logs non-`None` transitions and returns `Ok(())`.
pub async fn handle_transition(
    _tx: &mut Transaction<'_, Postgres>,
    monitor_id: Uuid,
    organization_id: Uuid,
    t: &Transition,
) -> Result<(), sqlx::Error> {
    if *t != Transition::None {
        tracing::info!(
            monitor_id = %monitor_id,
            organization_id = %organization_id,
            transition = ?t,
            "monitor state transition"
        );
    }
    Ok(())
}
