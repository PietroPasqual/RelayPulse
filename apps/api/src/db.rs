//! Database access helpers.
//!
//! `with_org` is the single entry point for tenant-scoped queries. It opens a
//! transaction, drops to the non-superuser `relaypulse_app` role (so Row Level
//! Security is enforced even if the pool connects as a privileged user) and sets
//! the `app.org_id` / `app.user_id` context the RLS policies read.
//!
//! Both statements are transaction-local (`SET LOCAL` / `set_config(.., true)`),
//! so the role and context vanish at commit/rollback and can never leak to the
//! next user of a pooled connection.

use sqlx::{PgPool, Postgres, Transaction};
use uuid::Uuid;

/// Role the application's queries run as. Subject to RLS (no BYPASSRLS).
pub const APP_ROLE: &str = "relaypulse_app";

/// Role the background scheduler/worker queries run as. Cross-tenant under RLS.
pub const WORKER_ROLE: &str = "relaypulse_worker";

/// Read-only role for unauthenticated public status page queries under RLS.
pub const PUBLIC_ROLE: &str = "relaypulse_public";

pub async fn with_org(
    pool: &PgPool,
    org_id: Option<Uuid>,
    user_id: Option<Uuid>,
) -> Result<Transaction<'static, Postgres>, sqlx::Error> {
    let mut tx = pool.begin().await?;
    sqlx::query(&format!("SET LOCAL ROLE {APP_ROLE}")).execute(&mut *tx).await?;
    sqlx::query("SELECT set_config('app.org_id', $1, true), set_config('app.user_id', $2, true)")
        .bind(org_id.map(|u| u.to_string()).unwrap_or_default())
        .bind(user_id.map(|u| u.to_string()).unwrap_or_default())
        .execute(&mut *tx)
        .await?;
    Ok(tx)
}

/// Opens a transaction scoped to the cross-tenant `relaypulse_worker` role.
pub async fn with_worker(pool: &PgPool) -> Result<Transaction<'static, Postgres>, sqlx::Error> {
    let mut tx = pool.begin().await?;
    sqlx::query(&format!("SET LOCAL ROLE {WORKER_ROLE}")).execute(&mut *tx).await?;
    Ok(tx)
}

/// Opens a read-only transaction scoped to the `relaypulse_public` role.
pub async fn with_public(pool: &PgPool) -> Result<Transaction<'static, Postgres>, sqlx::Error> {
    let mut tx = pool.begin().await?;
    sqlx::query(&format!("SET LOCAL ROLE {PUBLIC_ROLE}")).execute(&mut *tx).await?;
    Ok(tx)
}

/// Startup check that the database is migrated and the connecting role may
/// `SET ROLE relaypulse_app` / `SET ROLE relaypulse_worker` / `SET ROLE relaypulse_public`
/// and read the tables. Never mutates anything.
pub async fn self_check(pool: &PgPool) -> Result<(), sqlx::Error> {
    let mut tx = with_org(pool, None, None).await?;
    sqlx::query("SELECT 1 FROM organization_members LIMIT 0").execute(&mut *tx).await?;
    tx.rollback().await?;

    let mut wtx = with_worker(pool).await?;
    sqlx::query("SELECT 1 FROM monitors LIMIT 0").execute(&mut *wtx).await?;
    wtx.rollback().await?;

    let mut ptx = with_public(pool).await?;
    sqlx::query("SELECT 1 FROM incidents LIMIT 0").execute(&mut *ptx).await?;
    ptx.rollback().await
}
