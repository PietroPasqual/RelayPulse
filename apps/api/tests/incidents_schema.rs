use relaypulse_api::db::{self, with_org, with_public, with_worker};
use sqlx::{types::chrono::NaiveDate, PgPool, Row};
use uuid::Uuid;

async fn seed_org(pool: &PgPool, slug: &str, status_page_enabled: bool) -> Uuid {
    sqlx::query_scalar(
        "INSERT INTO organizations (name, slug, status_page_enabled) \
         VALUES ($1, $1, $2) RETURNING id",
    )
    .bind(slug)
    .bind(status_page_enabled)
    .fetch_one(pool)
    .await
    .unwrap()
}

async fn insert_monitor(pool: &PgPool, org_id: Uuid, name: &str, is_public: bool) -> Uuid {
    sqlx::query_scalar(
        "INSERT INTO monitors (organization_id, environment, name, url, interval_sec, is_public) \
         VALUES ($1, 'production', $2, 'https://example.com/health', 60, $3) RETURNING id",
    )
    .bind(org_id)
    .bind(name)
    .bind(is_public)
    .fetch_one(pool)
    .await
    .unwrap()
}

async fn insert_incident(
    pool: &PgPool,
    org_id: Uuid,
    monitor_id: Uuid,
    status: &str,
    root_cause: Option<&str>,
) -> Uuid {
    sqlx::query_scalar(
        "INSERT INTO incidents (organization_id, monitor_id, status, root_cause) \
         VALUES ($1, $2, $3, $4) RETURNING id",
    )
    .bind(org_id)
    .bind(monitor_id)
    .bind(status)
    .bind(root_cause)
    .fetch_one(pool)
    .await
    .unwrap()
}

#[sqlx::test(migrations = "../../migrations")]
async fn uq_one_open_incident_per_monitor_enforced(pool: PgPool) {
    let org = seed_org(&pool, "acme", false).await;
    let mon = insert_monitor(&pool, org, "api", false).await;

    let inc_id = insert_incident(&pool, org, mon, "open", Some("HTTP 503")).await;

    for dup_status in ["open", "acknowledged"] {
        let err = sqlx::query(
            "INSERT INTO incidents (organization_id, monitor_id, status) VALUES ($1, $2, $3)",
        )
        .bind(org)
        .bind(mon)
        .bind(dup_status)
        .execute(&pool)
        .await
        .unwrap_err();
        match err {
            sqlx::Error::Database(d) => assert_eq!(d.code().as_deref(), Some("23505")),
            e => panic!("expected unique violation (23505), got: {e:?}"),
        }
    }

    sqlx::query("UPDATE incidents SET status = 'acknowledged', acknowledged_at = now() WHERE id = $1")
        .bind(inc_id)
        .execute(&pool)
        .await
        .unwrap();

    let err = sqlx::query(
        "INSERT INTO incidents (organization_id, monitor_id, status) VALUES ($1, $2, 'open')",
    )
    .bind(org)
    .bind(mon)
    .execute(&pool)
    .await
    .unwrap_err();
    match err {
        sqlx::Error::Database(d) => assert_eq!(d.code().as_deref(), Some("23505")),
        e => panic!("expected unique violation (23505), got: {e:?}"),
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn resolved_incident_allows_new_open_incident(pool: PgPool) {
    let org = seed_org(&pool, "acme", false).await;
    let mon = insert_monitor(&pool, org, "api", false).await;

    let inc_1 = insert_incident(&pool, org, mon, "open", Some("timeout")).await;
    sqlx::query(
        "UPDATE incidents SET status = 'resolved', resolved_at = now(), mttr_seconds = 60 WHERE id = $1",
    )
    .bind(inc_1)
    .execute(&pool)
    .await
    .unwrap();

    let inc_2 = insert_incident(&pool, org, mon, "open", Some("HTTP 500")).await;
    assert_ne!(inc_1, inc_2);

    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM incidents WHERE monitor_id = $1")
        .bind(mon)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(count, 2);
}

#[sqlx::test(migrations = "../../migrations")]
async fn app_role_sees_only_own_org_incidents(pool: PgPool) {
    let org_a = seed_org(&pool, "org-a", false).await;
    let org_b = seed_org(&pool, "org-b", false).await;
    let mon_a = insert_monitor(&pool, org_a, "mon-a", false).await;
    let mon_b = insert_monitor(&pool, org_b, "mon-b", false).await;

    let inc_a = insert_incident(&pool, org_a, mon_a, "open", Some("HTTP 503")).await;
    let inc_b = insert_incident(&pool, org_b, mon_b, "open", Some("HTTP 502")).await;

    sqlx::query(
        "INSERT INTO incident_updates (incident_id, organization_id, message, is_public) \
         VALUES ($1, $2, 'Investigating A', true), ($3, $4, 'Investigating B', true)",
    )
    .bind(inc_a)
    .bind(org_a)
    .bind(inc_b)
    .bind(org_b)
    .execute(&pool)
    .await
    .unwrap();

    let day = NaiveDate::from_ymd_opt(2026, 12, 18).unwrap();
    sqlx::query(
        "INSERT INTO monitor_daily_rollups (monitor_id, organization_id, day, total_checks, successful_checks) \
         VALUES ($1, $2, $5, 10, 10), ($3, $4, $5, 10, 9)",
    )
    .bind(mon_a)
    .bind(org_a)
    .bind(mon_b)
    .bind(org_b)
    .bind(day)
    .execute(&pool)
    .await
    .unwrap();

    let mut tx = with_org(&pool, Some(org_a), None).await.unwrap();
    let inc_rows = sqlx::query("SELECT id, organization_id FROM incidents")
        .fetch_all(&mut *tx)
        .await
        .unwrap();
    assert_eq!(inc_rows.len(), 1);
    assert_eq!(inc_rows[0].get::<Uuid, _>("id"), inc_a);
    assert_eq!(inc_rows[0].get::<Uuid, _>("organization_id"), org_a);

    let upd_rows = sqlx::query("SELECT incident_id, organization_id FROM incident_updates")
        .fetch_all(&mut *tx)
        .await
        .unwrap();
    assert_eq!(upd_rows.len(), 1);
    assert_eq!(upd_rows[0].get::<Uuid, _>("incident_id"), inc_a);

    let rollup_rows = sqlx::query("SELECT monitor_id, organization_id FROM monitor_daily_rollups")
        .fetch_all(&mut *tx)
        .await
        .unwrap();
    assert_eq!(rollup_rows.len(), 1);
    assert_eq!(rollup_rows[0].get::<Uuid, _>("monitor_id"), mon_a);
    tx.rollback().await.unwrap();

    let mut no_ctx = with_org(&pool, None, None).await.unwrap();
    let n_inc: i64 = sqlx::query_scalar("SELECT count(*) FROM incidents")
        .fetch_one(&mut *no_ctx)
        .await
        .unwrap();
    let n_upd: i64 = sqlx::query_scalar("SELECT count(*) FROM incident_updates")
        .fetch_one(&mut *no_ctx)
        .await
        .unwrap();
    let n_rol: i64 = sqlx::query_scalar("SELECT count(*) FROM monitor_daily_rollups")
        .fetch_one(&mut *no_ctx)
        .await
        .unwrap();
    assert_eq!(n_inc, 0);
    assert_eq!(n_upd, 0);
    assert_eq!(n_rol, 0);
    no_ctx.rollback().await.unwrap();
}

#[sqlx::test(migrations = "../../migrations")]
async fn worker_can_insert_and_resolve_incidents(pool: PgPool) {
    let org_a = seed_org(&pool, "org-a", false).await;
    let org_b = seed_org(&pool, "org-b", false).await;
    let mon_a = insert_monitor(&pool, org_a, "mon-a", false).await;
    let mon_b = insert_monitor(&pool, org_b, "mon-b", false).await;

    sqlx::query("INSERT INTO check_results (monitor_id, organization_id, status) VALUES ($1, $2, 'up')")
        .bind(mon_a)
        .bind(org_a)
        .execute(&pool)
        .await
        .unwrap();

    let mut tx = with_worker(&pool).await.unwrap();
    let inc_id: Uuid = sqlx::query_scalar(
        "INSERT INTO incidents (organization_id, monitor_id, status, root_cause) \
         VALUES ($1, $2, 'open', 'timeout') RETURNING id",
    )
    .bind(org_a)
    .bind(mon_a)
    .fetch_one(&mut *tx)
    .await
    .unwrap();

    let upd = sqlx::query(
        "UPDATE incidents SET status = 'resolved', resolved_at = now(), mttr_seconds = 120 WHERE id = $1",
    )
    .bind(inc_id)
    .execute(&mut *tx)
    .await
    .unwrap();
    assert_eq!(upd.rows_affected(), 1);

    let day = NaiveDate::from_ymd_opt(2026, 12, 18).unwrap();
    sqlx::query(
        "INSERT INTO monitor_daily_rollups (monitor_id, organization_id, day, total_checks, successful_checks) \
         VALUES ($1, $2, $3, 5, 5)",
    )
    .bind(mon_b)
    .bind(org_b)
    .bind(day)
    .execute(&mut *tx)
    .await
    .unwrap();

    let del = sqlx::query("DELETE FROM check_results WHERE monitor_id = $1")
        .bind(mon_a)
        .execute(&mut *tx)
        .await
        .unwrap();
    assert_eq!(del.rows_affected(), 1);
    tx.rollback().await.unwrap();
}

#[sqlx::test(migrations = "../../migrations")]
async fn public_role_hides_disabled_org_and_private_monitors(pool: PgPool) {
    let org_enabled = seed_org(&pool, "enabled-org", true).await;
    let org_disabled = seed_org(&pool, "disabled-org", false).await;

    let mon_pub = insert_monitor(&pool, org_enabled, "public-api", true).await;
    let mon_priv = insert_monitor(&pool, org_enabled, "private-api", false).await;
    let mon_dis_pub = insert_monitor(&pool, org_disabled, "disabled-org-api", true).await;

    let inc_pub = insert_incident(&pool, org_enabled, mon_pub, "open", Some("HTTP 503")).await;
    insert_incident(&pool, org_enabled, mon_priv, "open", Some("HTTP 503")).await;
    insert_incident(&pool, org_disabled, mon_dis_pub, "open", Some("HTTP 503")).await;

    let day = NaiveDate::from_ymd_opt(2026, 12, 18).unwrap();
    for (mon, org) in [
        (mon_pub, org_enabled),
        (mon_priv, org_enabled),
        (mon_dis_pub, org_disabled),
    ] {
        sqlx::query(
            "INSERT INTO monitor_daily_rollups (monitor_id, organization_id, day, total_checks, successful_checks) \
             VALUES ($1, $2, $3, 10, 10)",
        )
        .bind(mon)
        .bind(org)
        .bind(day)
        .execute(&pool)
        .await
        .unwrap();
    }

    let mut tx = with_public(&pool).await.unwrap();

    let org_ids: Vec<Uuid> = sqlx::query_scalar("SELECT id FROM organizations")
        .fetch_all(&mut *tx)
        .await
        .unwrap();
    assert_eq!(org_ids, vec![org_enabled]);

    let mon_ids: Vec<Uuid> = sqlx::query_scalar("SELECT id FROM monitors")
        .fetch_all(&mut *tx)
        .await
        .unwrap();
    assert_eq!(mon_ids, vec![mon_pub]);

    let inc_ids: Vec<Uuid> = sqlx::query_scalar("SELECT id FROM incidents")
        .fetch_all(&mut *tx)
        .await
        .unwrap();
    assert_eq!(inc_ids, vec![inc_pub]);

    let rollup_mons: Vec<Uuid> = sqlx::query_scalar("SELECT monitor_id FROM monitor_daily_rollups")
        .fetch_all(&mut *tx)
        .await
        .unwrap();
    assert_eq!(rollup_mons, vec![mon_pub]);

    tx.rollback().await.unwrap();
}

#[sqlx::test(migrations = "../../migrations")]
async fn public_role_hides_private_incident_updates(pool: PgPool) {
    let org_enabled = seed_org(&pool, "enabled-org", true).await;
    let mon_pub = insert_monitor(&pool, org_enabled, "public-api", true).await;
    let mon_priv = insert_monitor(&pool, org_enabled, "private-api", false).await;

    let inc_pub = insert_incident(&pool, org_enabled, mon_pub, "open", Some("HTTP 503")).await;
    let inc_priv = insert_incident(&pool, org_enabled, mon_priv, "open", Some("HTTP 503")).await;

    let upd_pub: Uuid = sqlx::query_scalar(
        "INSERT INTO incident_updates (incident_id, organization_id, message, is_public) \
         VALUES ($1, $2, 'Public update', true) RETURNING id",
    )
    .bind(inc_pub)
    .bind(org_enabled)
    .fetch_one(&pool)
    .await
    .unwrap();

    sqlx::query(
        "INSERT INTO incident_updates (incident_id, organization_id, message, is_public) \
         VALUES ($1, $2, 'Internal note', false), ($3, $2, 'Private monitor update', true)",
    )
    .bind(inc_pub)
    .bind(org_enabled)
    .bind(inc_priv)
    .execute(&pool)
    .await
    .unwrap();

    let mut tx = with_public(&pool).await.unwrap();
    let upd_ids: Vec<Uuid> = sqlx::query_scalar("SELECT id FROM incident_updates")
        .fetch_all(&mut *tx)
        .await
        .unwrap();
    assert_eq!(upd_ids, vec![upd_pub]);
    tx.rollback().await.unwrap();
}

#[sqlx::test(migrations = "../../migrations")]
async fn with_public_sets_current_user(pool: PgPool) {
    let mut tx = with_public(&pool).await.unwrap();
    let user: String = sqlx::query_scalar("SELECT current_user::text")
        .fetch_one(&mut *tx)
        .await
        .unwrap();
    assert_eq!(user, db::PUBLIC_ROLE);
    tx.rollback().await.unwrap();
}
