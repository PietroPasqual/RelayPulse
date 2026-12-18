use relaypulse_api::db::self_check;
use sqlx::{postgres::PgPoolOptions, PgPool};
use uuid::Uuid;

#[sqlx::test(migrations = "../../migrations")]
async fn succeeds_on_migrated_db(pool: PgPool) {
    self_check(&pool).await.unwrap();
}

#[sqlx::test(migrations = false)]
async fn fails_on_unmigrated_db(pool: PgPool) {
    // The cluster-wide role may exist from other test DBs; the tables do not.
    assert!(self_check(&pool).await.is_err());
}

#[sqlx::test(migrations = "../../migrations")]
async fn fails_when_login_role_is_not_member_of_app_role(pool: PgPool) {
    let role = format!("rp_nomember_{}", Uuid::new_v4().simple());
    sqlx::query(&format!("CREATE ROLE {role} LOGIN NOSUPERUSER")).execute(&pool).await.unwrap();
    let db: String = sqlx::query_scalar("SELECT current_database()").fetch_one(&pool).await.unwrap();
    sqlx::query(&format!("GRANT CONNECT ON DATABASE \"{db}\" TO {role}")).execute(&pool).await.unwrap();
    sqlx::query(&format!("GRANT USAGE ON SCHEMA public TO {role}")).execute(&pool).await.unwrap();

    let opts = pool.connect_options().as_ref().clone().username(&role);
    let limited = PgPoolOptions::new().max_connections(1).connect_with(opts).await.unwrap();
    let res = self_check(&limited).await;
    limited.close().await;
    sqlx::query(&format!("DROP OWNED BY {role}")).execute(&pool).await.unwrap();
    sqlx::query(&format!("DROP ROLE {role}")).execute(&pool).await.unwrap();
    assert!(res.is_err(), "self_check must fail without membership in relaypulse_app");
}
