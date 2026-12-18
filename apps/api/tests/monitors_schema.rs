use relaypulse_api::db::{self, self_check, with_org, with_worker};
use sqlx::{postgres::PgPoolOptions, PgPool, Row};
use uuid::Uuid;

async fn seed_org(pool: &PgPool, slug: &str) -> Uuid {
    sqlx::query_scalar("INSERT INTO organizations (name, slug) VALUES ($1, $1) RETURNING id")
        .bind(slug)
        .fetch_one(pool)
        .await
        .unwrap()
}

async fn insert_monitor(pool: &PgPool, org_id: Uuid, name: &str, interval_sec: i32) -> Uuid {
    sqlx::query_scalar(
        "INSERT INTO monitors (organization_id, environment, name, url, interval_sec) \
         VALUES ($1, 'production', $2, 'https://example.com/health', $3) RETURNING id",
    )
    .bind(org_id)
    .bind(name)
    .bind(interval_sec)
    .fetch_one(pool)
    .await
    .unwrap()
}

#[sqlx::test(migrations = "../../migrations")]
async fn interval_outside_allowed_set_rejected(pool: PgPool) {
    let org = seed_org(&pool, "acme").await;

    let err = sqlx::query(
        "INSERT INTO monitors (organization_id, environment, name, url, interval_sec) \
         VALUES ($1, 'production', 'bad', 'https://example.com', 45)",
    )
    .bind(org)
    .execute(&pool)
    .await
    .unwrap_err();
    match err {
        sqlx::Error::Database(d) => assert_eq!(d.code().as_deref(), Some("23514")),
        e => panic!("unexpected error: {e:?}"),
    }

    for interval in [30, 60, 300, 900] {
        insert_monitor(&pool, org, &format!("ok-{interval}"), interval).await;
    }
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM monitors WHERE organization_id = $1")
        .bind(org)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(count, 4);
}

#[sqlx::test(migrations = "../../migrations")]
async fn timeout_above_15000_rejected(pool: PgPool) {
    let org = seed_org(&pool, "acme").await;
    let err = sqlx::query(
        "INSERT INTO monitors (organization_id, environment, name, url, interval_sec, timeout_ms) \
         VALUES ($1, 'production', 'slow', 'https://example.com', 60, 15001)",
    )
    .bind(org)
    .execute(&pool)
    .await
    .unwrap_err();
    match err {
        sqlx::Error::Database(d) => assert_eq!(d.code().as_deref(), Some("23514")),
        e => panic!("unexpected error: {e:?}"),
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn invalid_status_rejected(pool: PgPool) {
    let org = seed_org(&pool, "acme").await;
    let err = sqlx::query(
        "INSERT INTO monitors (organization_id, environment, name, url, interval_sec, status) \
         VALUES ($1, 'production', 'bad-status', 'https://example.com', 60, 'unknown')",
    )
    .bind(org)
    .execute(&pool)
    .await
    .unwrap_err();
    match err {
        sqlx::Error::Database(d) => assert_eq!(d.code().as_deref(), Some("23514")),
        e => panic!("unexpected error: {e:?}"),
    }

    let mon_id = insert_monitor(&pool, org, "ok", 60).await;
    let err = sqlx::query(
        "INSERT INTO check_results (monitor_id, organization_id, status) VALUES ($1, $2, 'bogus')",
    )
    .bind(mon_id)
    .bind(org)
    .execute(&pool)
    .await
    .unwrap_err();
    match err {
        sqlx::Error::Database(d) => assert_eq!(d.code().as_deref(), Some("23514")),
        e => panic!("unexpected error: {e:?}"),
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn app_role_sees_only_own_org_monitors(pool: PgPool) {
    let org_a = seed_org(&pool, "org-a").await;
    let org_b = seed_org(&pool, "org-b").await;
    let mon_a = insert_monitor(&pool, org_a, "mon-a", 60).await;
    let mon_b = insert_monitor(&pool, org_b, "mon-b", 60).await;

    sqlx::query("INSERT INTO check_results (monitor_id, organization_id, status) VALUES ($1, $2, 'up')")
        .bind(mon_a)
        .bind(org_a)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO check_results (monitor_id, organization_id, status) VALUES ($1, $2, 'fail')")
        .bind(mon_b)
        .bind(org_b)
        .execute(&pool)
        .await
        .unwrap();

    // Assert superuser sees both rows first so zero/single counts below are meaningful.
    let total_monitors: i64 = sqlx::query_scalar("SELECT count(*) FROM monitors").fetch_one(&pool).await.unwrap();
    let total_results: i64 = sqlx::query_scalar("SELECT count(*) FROM check_results").fetch_one(&pool).await.unwrap();
    assert_eq!(total_monitors, 2);
    assert_eq!(total_results, 2);

    let mut tx = with_org(&pool, Some(org_a), None).await.unwrap();
    let rows = sqlx::query("SELECT id, organization_id FROM monitors").fetch_all(&mut *tx).await.unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].get::<Uuid, _>("id"), mon_a);
    assert_eq!(rows[0].get::<Uuid, _>("organization_id"), org_a);

    let cr_rows = sqlx::query("SELECT monitor_id, organization_id FROM check_results")
        .fetch_all(&mut *tx)
        .await
        .unwrap();
    assert_eq!(cr_rows.len(), 1);
    assert_eq!(cr_rows[0].get::<Uuid, _>("monitor_id"), mon_a);
    tx.rollback().await.unwrap();
}

#[sqlx::test(migrations = "../../migrations")]
async fn app_role_without_org_context_sees_none(pool: PgPool) {
    let org = seed_org(&pool, "org-a").await;
    let mon = insert_monitor(&pool, org, "mon-a", 60).await;
    sqlx::query("INSERT INTO check_results (monitor_id, organization_id, status) VALUES ($1, $2, 'up')")
        .bind(mon)
        .bind(org)
        .execute(&pool)
        .await
        .unwrap();

    let total: i64 = sqlx::query_scalar("SELECT count(*) FROM monitors").fetch_one(&pool).await.unwrap();
    assert_eq!(total, 1);

    let mut tx = with_org(&pool, None, None).await.unwrap();
    let n_mon: i64 = sqlx::query_scalar("SELECT count(*) FROM monitors").fetch_one(&mut *tx).await.unwrap();
    let n_cr: i64 = sqlx::query_scalar("SELECT count(*) FROM check_results").fetch_one(&mut *tx).await.unwrap();
    assert_eq!(n_mon, 0);
    assert_eq!(n_cr, 0);
    tx.rollback().await.unwrap();
}

#[sqlx::test(migrations = "../../migrations")]
async fn app_role_cannot_insert_check_results(pool: PgPool) {
    let org = seed_org(&pool, "org-a").await;
    let mon = insert_monitor(&pool, org, "mon-a", 60).await;

    let mut tx = with_org(&pool, Some(org), None).await.unwrap();
    let err = sqlx::query(
        "INSERT INTO check_results (monitor_id, organization_id, status) VALUES ($1, $2, 'up')",
    )
    .bind(mon)
    .bind(org)
    .execute(&mut *tx)
    .await
    .unwrap_err();
    match err {
        sqlx::Error::Database(d) => assert_eq!(d.code().as_deref(), Some("42501")),
        e => panic!("expected permission denied (42501), got: {e:?}"),
    }
    tx.rollback().await.unwrap();
}

#[sqlx::test(migrations = "../../migrations")]
async fn worker_role_sees_monitors_of_all_orgs(pool: PgPool) {
    let org_a = seed_org(&pool, "org-a").await;
    let org_b = seed_org(&pool, "org-b").await;
    let mon_a = insert_monitor(&pool, org_a, "mon-a", 60).await;
    let mon_b = insert_monitor(&pool, org_b, "mon-b", 60).await;

    let mut tx = with_worker(&pool).await.unwrap();
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM monitors").fetch_one(&mut *tx).await.unwrap();
    assert_eq!(count, 2);

    // Worker can update monitors across orgs and insert check_results across orgs.
    let upd = sqlx::query("UPDATE monitors SET status = 'up' WHERE id = $1")
        .bind(mon_a)
        .execute(&mut *tx)
        .await
        .unwrap();
    assert_eq!(upd.rows_affected(), 1);

    sqlx::query("INSERT INTO check_results (monitor_id, organization_id, status) VALUES ($1, $2, 'up')")
        .bind(mon_b)
        .bind(org_b)
        .execute(&mut *tx)
        .await
        .unwrap();

    let cr_count: i64 = sqlx::query_scalar("SELECT count(*) FROM check_results").fetch_one(&mut *tx).await.unwrap();
    assert_eq!(cr_count, 1);
    tx.rollback().await.unwrap();
}

#[sqlx::test(migrations = "../../migrations")]
async fn worker_cannot_delete_monitors(pool: PgPool) {
    let org = seed_org(&pool, "org-a").await;
    let mon = insert_monitor(&pool, org, "mon-a", 60).await;

    let mut tx = with_worker(&pool).await.unwrap();
    let err = sqlx::query("DELETE FROM monitors WHERE id = $1")
        .bind(mon)
        .execute(&mut *tx)
        .await
        .unwrap_err();
    match err {
        sqlx::Error::Database(d) => assert_eq!(d.code().as_deref(), Some("42501")),
        e => panic!("expected permission denied (42501), got: {e:?}"),
    }
    tx.rollback().await.unwrap();
}

#[sqlx::test(migrations = "../../migrations")]
async fn other_role_with_grants_default_denied(pool: PgPool) {
    let org = seed_org(&pool, "org-a").await;
    let mon = insert_monitor(&pool, org, "mon-a", 60).await;
    sqlx::query("INSERT INTO check_results (monitor_id, organization_id, status) VALUES ($1, $2, 'up')")
        .bind(mon)
        .bind(org)
        .execute(&pool)
        .await
        .unwrap();

    let role = format!("rp_other_{}", Uuid::new_v4().simple());
    sqlx::query(&format!("CREATE ROLE {role} NOLOGIN NOSUPERUSER NOBYPASSRLS"))
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query(&format!("GRANT USAGE ON SCHEMA public TO {role}")).execute(&pool).await.unwrap();
    sqlx::query(&format!(
        "GRANT SELECT, INSERT, UPDATE, DELETE ON monitors, check_results TO {role}"
    ))
    .execute(&pool)
    .await
    .unwrap();

    let mut tx = pool.begin().await.unwrap();
    sqlx::query(&format!("SET LOCAL ROLE {role}")).execute(&mut *tx).await.unwrap();
    for t in ["monitors", "check_results"] {
        let n: i64 = sqlx::query_scalar(&format!("SELECT count(*) FROM {t}"))
            .fetch_one(&mut *tx)
            .await
            .unwrap();
        assert_eq!(n, 0, "{t} must be invisible to a role without a policy");
    }
    let err = sqlx::query(
        "INSERT INTO monitors (organization_id, environment, name, url, interval_sec) \
         VALUES ($1, 'production', 'evil', 'https://example.com', 60)",
    )
    .bind(org)
    .execute(&mut *tx)
    .await
    .expect_err("insert must be rejected by RLS");
    assert!(err.to_string().contains("row-level security"), "{err}");
    tx.rollback().await.unwrap();

    sqlx::query(&format!("DROP OWNED BY {role}")).execute(&pool).await.unwrap();
    sqlx::query(&format!("DROP ROLE {role}")).execute(&pool).await.unwrap();
}

#[sqlx::test(migrations = "../../migrations")]
async fn with_worker_sets_current_user(pool: PgPool) {
    let mut tx = with_worker(&pool).await.unwrap();
    let user: String = sqlx::query_scalar("SELECT current_user::text").fetch_one(&mut *tx).await.unwrap();
    assert_eq!(user, db::WORKER_ROLE);
    tx.rollback().await.unwrap();
}

#[sqlx::test(migrations = "../../migrations")]
async fn self_check_fails_without_worker_role(pool: PgPool) {
    let role = format!("rp_noworker_{}", Uuid::new_v4().simple());
    sqlx::query(&format!("CREATE ROLE {role} LOGIN PASSWORD 'relaypulse' NOSUPERUSER"))
        .execute(&pool)
        .await
        .unwrap();
    let db_name: String = sqlx::query_scalar("SELECT current_database()").fetch_one(&pool).await.unwrap();
    sqlx::query(&format!("GRANT CONNECT ON DATABASE \"{db_name}\" TO {role}"))
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query(&format!("GRANT USAGE ON SCHEMA public TO {role}"))
        .execute(&pool)
        .await
        .unwrap();
    // Grant app role so it passes the app_role check and specifically fails on worker_role.
    sqlx::query(&format!("GRANT {} TO {role}", db::APP_ROLE))
        .execute(&pool)
        .await
        .unwrap();

    let opts = pool.connect_options().as_ref().clone().username(&role).password("relaypulse");
    let limited = PgPoolOptions::new().max_connections(1).connect_with(opts).await.unwrap();
    let res = self_check(&limited).await;
    limited.close().await;

    sqlx::query(&format!("DROP OWNED BY {role}")).execute(&pool).await.unwrap();
    sqlx::query(&format!("DROP ROLE {role}")).execute(&pool).await.unwrap();
    assert!(res.is_err(), "self_check must fail without membership in relaypulse_worker");
}
