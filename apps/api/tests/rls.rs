//! Row Level Security is the second barrier. These tests seed as the (superuser)
//! test connection, then switch to `relaypulse_app` so RLS is really enforced.
//! Every "blocked" assertion is paired with proof that the rows exist.

use relaypulse_api::db::with_org;
use sqlx::{PgPool, Row};
use uuid::Uuid;

struct Seed {
    org_a: Uuid,
    org_b: Uuid,
    user_a: Uuid,
    user_b: Uuid,
}

/// Seeds two orgs, one member and one api key each, as the superuser.
async fn seed(pool: &PgPool) -> Seed {
    let s = Seed {
        org_a: Uuid::new_v4(),
        org_b: Uuid::new_v4(),
        user_a: Uuid::new_v4(),
        user_b: Uuid::new_v4(),
    };
    for (org, slug, user, hash) in
        [(s.org_a, "org-a", s.user_a, "hash-a"), (s.org_b, "org-b", s.user_b, "hash-b")]
    {
        sqlx::query("INSERT INTO organizations (id, name, slug) VALUES ($1, $2, $2)")
            .bind(org)
            .bind(slug)
            .execute(pool)
            .await
            .unwrap();
        sqlx::query("INSERT INTO organization_members (organization_id, user_id, role) VALUES ($1, $2, 'owner')")
            .bind(org)
            .bind(user)
            .execute(pool)
            .await
            .unwrap();
        sqlx::query(
            "INSERT INTO api_keys (organization_id, environment, name, key_prefix, key_hash) \
             VALUES ($1, 'production', 'k', 'rp_live_', $2)",
        )
        .bind(org)
        .bind(hash)
        .execute(pool)
        .await
        .unwrap();
    }
    s
}

async fn count(pool: &PgPool, table: &str) -> i64 {
    sqlx::query_scalar(&format!("SELECT count(*) FROM {table}")).fetch_one(pool).await.unwrap()
}

#[sqlx::test(migrations = "../../migrations")]
async fn query_without_org_setting_returns_no_rows(pool: PgPool) {
    seed(&pool).await;
    // Rows exist (superuser sees them), so "no rows" below is meaningful.
    assert_eq!(count(&pool, "organization_members").await, 2);
    assert_eq!(count(&pool, "api_keys").await, 2);
    assert_eq!(count(&pool, "organizations").await, 2);

    let mut tx = pool.begin().await.unwrap();
    sqlx::query("SET LOCAL ROLE relaypulse_app").execute(&mut *tx).await.unwrap();
    for table in ["organization_members", "api_keys", "organizations"] {
        let n: i64 = sqlx::query_scalar(&format!("SELECT count(*) FROM {table}"))
            .fetch_one(&mut *tx)
            .await
            .unwrap();
        assert_eq!(n, 0, "{table} must be invisible without app.org_id");
    }
    // Also through the helper with no context at all.
    tx.rollback().await.unwrap();
    let mut tx = with_org(&pool, None, None).await.unwrap();
    let n: i64 = sqlx::query_scalar("SELECT count(*) FROM organization_members")
        .fetch_one(&mut *tx)
        .await
        .unwrap();
    assert_eq!(n, 0);
}

#[sqlx::test(migrations = "../../migrations")]
async fn org_a_context_cannot_select_org_b_rows_even_with_unfiltered_query(pool: PgPool) {
    let s = seed(&pool).await;
    assert_eq!(count(&pool, "organization_members").await, 2);

    let mut tx = with_org(&pool, Some(s.org_a), None).await.unwrap();
    // No WHERE clause at all.
    let rows = sqlx::query("SELECT organization_id, user_id FROM organization_members")
        .fetch_all(&mut *tx)
        .await
        .unwrap();
    assert_eq!(rows.len(), 1, "own org's row is visible (policy is not blanket-deny)");
    assert_eq!(rows[0].get::<Uuid, _>("organization_id"), s.org_a);

    // Explicitly asking for org B's rows still yields nothing.
    let n: i64 = sqlx::query_scalar("SELECT count(*) FROM organization_members WHERE organization_id = $1")
        .bind(s.org_b)
        .fetch_one(&mut *tx)
        .await
        .unwrap();
    assert_eq!(n, 0);
    let orgs: Vec<Uuid> = sqlx::query_scalar("SELECT id FROM organizations").fetch_all(&mut *tx).await.unwrap();
    assert_eq!(orgs, vec![s.org_a]);

    // Writes cannot reach org B either: exactly org A's single row is touched.
    let upd = sqlx::query("UPDATE organization_members SET invited_by = $1")
        .bind(s.user_b)
        .execute(&mut *tx)
        .await
        .unwrap();
    assert_eq!(upd.rows_affected(), 1);
    let upd_b = sqlx::query("UPDATE organization_members SET invited_by = $1 WHERE organization_id = $2")
        .bind(s.user_a)
        .bind(s.org_b)
        .execute(&mut *tx)
        .await
        .unwrap();
    assert_eq!(upd_b.rows_affected(), 0);
    let del_b = sqlx::query("DELETE FROM organization_members WHERE organization_id = $1")
        .bind(s.org_b)
        .execute(&mut *tx)
        .await
        .unwrap();
    assert_eq!(del_b.rows_affected(), 0);
    tx.rollback().await.unwrap();
    let role_b: String = sqlx::query_scalar("SELECT role FROM organization_members WHERE organization_id = $1")
        .bind(s.org_b)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(role_b, "owner");
}

#[sqlx::test(migrations = "../../migrations")]
async fn org_a_context_cannot_insert_org_b_rows(pool: PgPool) {
    let s = seed(&pool).await;
    let mut tx = with_org(&pool, Some(s.org_a), Some(s.user_a)).await.unwrap();

    let member = sqlx::query(
        "INSERT INTO organization_members (organization_id, user_id, role) VALUES ($1, $2, 'viewer')",
    )
    .bind(s.org_b)
    .bind(Uuid::new_v4())
    .execute(&mut *tx)
    .await;
    assert!(member.is_err(), "insert into org B must be rejected by WITH CHECK");
    drop(tx);

    // Self-granting membership in another org via the user_id arm is rejected too.
    let mut tx = with_org(&pool, Some(s.org_a), Some(s.user_a)).await.unwrap();
    let selfgrant = sqlx::query(
        "INSERT INTO organization_members (organization_id, user_id, role) VALUES ($1, $2, 'owner')",
    )
    .bind(s.org_b)
    .bind(s.user_a)
    .execute(&mut *tx)
    .await;
    assert!(selfgrant.is_err(), "user_id arm must not allow joining another org");
    drop(tx);

    let mut tx = with_org(&pool, Some(s.org_a), Some(s.user_a)).await.unwrap();
    let key = sqlx::query(
        "INSERT INTO api_keys (organization_id, environment, name, key_prefix, key_hash) \
         VALUES ($1, 'production', 'x', 'rp_live_', 'evil')",
    )
    .bind(s.org_b)
    .execute(&mut *tx)
    .await;
    assert!(key.is_err(), "api key insert into org B must be rejected");
    drop(tx);

    // Control: the same insert for its own org works.
    let mut tx = with_org(&pool, Some(s.org_a), Some(s.user_a)).await.unwrap();
    sqlx::query(
        "INSERT INTO api_keys (organization_id, environment, name, key_prefix, key_hash) \
         VALUES ($1, 'production', 'ok', 'rp_live_', 'fine')",
    )
    .bind(s.org_a)
    .execute(&mut *tx)
    .await
    .unwrap();
    tx.commit().await.unwrap();
    assert_eq!(count(&pool, "organization_members").await, 2);
    assert_eq!(count(&pool, "api_keys").await, 3);
}

#[sqlx::test(migrations = "../../migrations")]
async fn with_org_setting_does_not_leak_across_pooled_connections(pool: PgPool) {
    let s = seed(&pool).await;
    let single = sqlx::postgres::PgPoolOptions::new()
        .max_connections(1)
        .connect_with((*pool.connect_options()).clone())
        .await
        .unwrap();

    let original: String = sqlx::query_scalar("SELECT current_user").fetch_one(&single).await.unwrap();
    assert_ne!(original, "relaypulse_app");

    let mut tx = with_org(&single, Some(s.org_a), Some(s.user_a)).await.unwrap();
    let inside: String = sqlx::query_scalar("SELECT current_setting('app.org_id', true)")
        .fetch_one(&mut *tx)
        .await
        .unwrap();
    assert_eq!(inside, s.org_a.to_string());
    tx.commit().await.unwrap();

    // Same (only) physical connection, plain query.
    let org: Option<String> = sqlx::query_scalar("SELECT current_setting('app.org_id', true)")
        .fetch_one(&single)
        .await
        .unwrap();
    assert!(org.unwrap_or_default().is_empty(), "app.org_id leaked past commit");
    let user: Option<String> = sqlx::query_scalar("SELECT current_setting('app.user_id', true)")
        .fetch_one(&single)
        .await
        .unwrap();
    assert!(user.unwrap_or_default().is_empty(), "app.user_id leaked past commit");
    let after: String = sqlx::query_scalar("SELECT current_user").fetch_one(&single).await.unwrap();
    assert_eq!(after, original, "role leaked past commit");

    // Rollback path too.
    let tx = with_org(&single, Some(s.org_a), None).await.unwrap();
    tx.rollback().await.unwrap();
    let after: String = sqlx::query_scalar("SELECT current_user").fetch_one(&single).await.unwrap();
    assert_eq!(after, original);
}

#[sqlx::test(migrations = "../../migrations")]
async fn superuser_bypass_is_not_what_app_uses(pool: PgPool) {
    let s = seed(&pool).await;
    // The test connection itself bypasses RLS: it sees both orgs' rows.
    let is_super: bool = sqlx::query_scalar("SELECT rolsuper FROM pg_roles WHERE rolname = current_user")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert!(is_super, "precondition: test connection is a superuser");
    assert_eq!(count(&pool, "organization_members").await, 2);

    // The helper really switches to the restricted role.
    let mut tx = with_org(&pool, Some(s.org_a), None).await.unwrap();
    let who: String = sqlx::query_scalar("SELECT current_user").fetch_one(&mut *tx).await.unwrap();
    assert_eq!(who, "relaypulse_app");
    let n: i64 = sqlx::query_scalar("SELECT count(*) FROM organization_members").fetch_one(&mut *tx).await.unwrap();
    assert_eq!(n, 1);

    // And that role can neither bypass RLS nor is a superuser, and RLS is forced.
    let (sup, bypass): (bool, bool) =
        sqlx::query_as("SELECT rolsuper, rolbypassrls FROM pg_roles WHERE rolname = 'relaypulse_app'")
            .fetch_one(&mut *tx)
            .await
            .unwrap();
    assert!(!sup && !bypass);
    let forced: Vec<(String, bool, bool)> = sqlx::query_as(
        "SELECT relname::text, relrowsecurity, relforcerowsecurity FROM pg_class \
         WHERE relname IN ('organizations','organization_members','api_keys') ORDER BY relname",
    )
    .fetch_all(&mut *tx)
    .await
    .unwrap();
    assert_eq!(forced.len(), 3);
    assert!(forced.iter().all(|(_, on, force)| *on && *force), "{forced:?}");
}

#[sqlx::test(migrations = "../../migrations")]
async fn api_keys_are_isolated_per_org(pool: PgPool) {
    let s = seed(&pool).await;
    assert_eq!(count(&pool, "api_keys").await, 2);

    let mut tx = with_org(&pool, Some(s.org_a), Some(s.user_a)).await.unwrap();
    let hashes: Vec<String> = sqlx::query_scalar("SELECT key_hash FROM api_keys").fetch_all(&mut *tx).await.unwrap();
    assert_eq!(hashes, vec!["hash-a".to_string()]);
    let upd = sqlx::query("UPDATE api_keys SET revoked_at = now() WHERE key_hash = 'hash-b'")
        .execute(&mut *tx)
        .await
        .unwrap();
    assert_eq!(upd.rows_affected(), 0);
    let del = sqlx::query("DELETE FROM api_keys WHERE key_hash = 'hash-b'").execute(&mut *tx).await.unwrap();
    assert_eq!(del.rows_affected(), 0);
    tx.commit().await.unwrap();

    // user_id alone grants nothing on api_keys (org arm only).
    let mut tx = with_org(&pool, None, Some(s.user_a)).await.unwrap();
    let n: i64 = sqlx::query_scalar("SELECT count(*) FROM api_keys").fetch_one(&mut *tx).await.unwrap();
    assert_eq!(n, 0);
    drop(tx);

    let revoked: i64 = sqlx::query_scalar("SELECT count(*) FROM api_keys WHERE revoked_at IS NOT NULL")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(revoked, 0);
}

#[sqlx::test(migrations = "../../migrations")]
async fn user_context_lists_only_own_memberships_and_orgs(pool: PgPool) {
    let s = seed(&pool).await;
    let mut tx = with_org(&pool, None, Some(s.user_a)).await.unwrap();
    let orgs: Vec<Uuid> = sqlx::query_scalar("SELECT id FROM organizations").fetch_all(&mut *tx).await.unwrap();
    assert_eq!(orgs, vec![s.org_a]);
    let members: Vec<Uuid> = sqlx::query_scalar("SELECT user_id FROM organization_members").fetch_all(&mut *tx).await.unwrap();
    assert_eq!(members, vec![s.user_a]);
    assert_ne!(s.user_b, s.user_a);
}

/// A user who belongs to BOTH orgs, acting in org A's context, must not be able
/// to touch org B (the user_id arm of members_select exposes both memberships).
#[sqlx::test(migrations = "../../migrations")]
async fn multi_org_user_in_org_a_context_cannot_touch_org_b(pool: PgPool) {
    let s = seed(&pool).await;
    // user_a: owner of A (seeded) and viewer of B. Extra viewer in A.
    let extra = Uuid::new_v4();
    for (org, user) in [(s.org_b, s.user_a), (s.org_a, extra)] {
        sqlx::query("INSERT INTO organization_members (organization_id, user_id, role) VALUES ($1, $2, 'viewer')")
            .bind(org)
            .bind(user)
            .execute(&pool)
            .await
            .unwrap();
    }
    assert_eq!(count(&pool, "organizations").await, 2);
    assert_eq!(count(&pool, "organization_members").await, 4);
    assert_eq!(count(&pool, "api_keys").await, 2);

    // Sanity: without app.org_id the user does see both memberships and both orgs.
    let mut tx = with_org(&pool, None, Some(s.user_a)).await.unwrap();
    let n: i64 = sqlx::query_scalar("SELECT count(*) FROM organization_members").fetch_one(&mut *tx).await.unwrap();
    assert_eq!(n, 2);
    let n: i64 = sqlx::query_scalar("SELECT count(*) FROM organizations").fetch_one(&mut *tx).await.unwrap();
    assert_eq!(n, 2);
    drop(tx);

    // (a) organizations: unfiltered UPDATE and DELETE affect only org A.
    let mut tx = with_org(&pool, Some(s.org_a), Some(s.user_a)).await.unwrap();
    let upd = sqlx::query("UPDATE organizations SET name = 'pwned'").execute(&mut *tx).await.unwrap();
    assert_eq!(upd.rows_affected(), 1);
    tx.commit().await.unwrap();
    let names: Vec<(Uuid, String)> = sqlx::query_as("SELECT id, name FROM organizations").fetch_all(&pool).await.unwrap();
    for (id, name) in names {
        assert_eq!(name == "pwned", id == s.org_a, "only org A renamed");
    }
    // Moving a row to another org id is rejected by WITH CHECK.
    let mut tx = with_org(&pool, Some(s.org_a), Some(s.user_a)).await.unwrap();
    assert!(sqlx::query("UPDATE organizations SET id = $1").bind(s.org_b).execute(&mut *tx).await.is_err());
    drop(tx);

    // (b) members and api_keys: unfiltered writes never touch B's rows.
    let mut tx = with_org(&pool, Some(s.org_a), Some(s.user_a)).await.unwrap();
    let upd = sqlx::query("UPDATE organization_members SET invited_by = $1").bind(s.user_b).execute(&mut *tx).await.unwrap();
    assert_eq!(upd.rows_affected(), 2, "org A has two members");
    let upd = sqlx::query("UPDATE api_keys SET name = 'x'").execute(&mut *tx).await.unwrap();
    assert_eq!(upd.rows_affected(), 1);
    let del = sqlx::query("DELETE FROM organization_members WHERE role = 'viewer'").execute(&mut *tx).await.unwrap();
    assert_eq!(del.rows_affected(), 1, "only A's viewer; user_a's viewer row in B survives");
    let del = sqlx::query("DELETE FROM api_keys").execute(&mut *tx).await.unwrap();
    assert_eq!(del.rows_affected(), 1);
    tx.commit().await.unwrap();
    let b_members: i64 = sqlx::query_scalar("SELECT count(*) FROM organization_members WHERE organization_id = $1 AND invited_by IS NULL")
        .bind(s.org_b).fetch_one(&pool).await.unwrap();
    assert_eq!(b_members, 2, "org B members untouched");
    let b_keys: i64 = sqlx::query_scalar("SELECT count(*) FROM api_keys WHERE organization_id = $1 AND name = 'k'")
        .bind(s.org_b).fetch_one(&pool).await.unwrap();
    assert_eq!(b_keys, 1);

    // (c) inserting a member row into org B is rejected.
    let mut tx = with_org(&pool, Some(s.org_a), Some(s.user_a)).await.unwrap();
    let ins = sqlx::query("INSERT INTO organization_members (organization_id, user_id, role) VALUES ($1, $2, 'viewer')")
        .bind(s.org_b).bind(Uuid::new_v4()).execute(&mut *tx).await;
    assert!(ins.is_err());
    drop(tx);

    // (a, delete) unfiltered DELETE on organizations removes only org A.
    let mut tx = with_org(&pool, Some(s.org_a), Some(s.user_a)).await.unwrap();
    let del = sqlx::query("DELETE FROM organizations").execute(&mut *tx).await.unwrap();
    assert_eq!(del.rows_affected(), 1);
    tx.commit().await.unwrap();
    let left: Vec<(Uuid, String)> = sqlx::query_as("SELECT id, name FROM organizations").fetch_all(&pool).await.unwrap();
    assert_eq!(left, vec![(s.org_b, "org-b".to_string())], "B exists with original name");
    assert_eq!(count(&pool, "organization_members").await, 2, "B's members survive");
    assert_eq!(count(&pool, "api_keys").await, 1, "B's key survives");
}

/// Policies are scoped `TO relaypulse_app`: any other non-bypass role (e.g. a
/// Supabase `anon`/`authenticated` role with default table privileges) falls
/// through to default-deny even when it holds table privileges.
#[sqlx::test(migrations = "../../migrations")]
async fn other_roles_with_table_grants_are_default_denied(pool: PgPool) {
    seed(&pool).await;
    let role = format!("rp_other_{}", Uuid::new_v4().simple());
    sqlx::query(&format!("CREATE ROLE {role} NOLOGIN NOSUPERUSER NOBYPASSRLS"))
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query(&format!("GRANT USAGE ON SCHEMA public TO {role}")).execute(&pool).await.unwrap();
    sqlx::query(&format!(
        "GRANT SELECT, INSERT, UPDATE, DELETE ON organizations, organization_members, api_keys TO {role}"
    ))
    .execute(&pool)
    .await
    .unwrap();

    let mut tx = pool.begin().await.unwrap();
    sqlx::query(&format!("SET LOCAL ROLE {role}")).execute(&mut *tx).await.unwrap();
    for t in ["organizations", "organization_members", "api_keys"] {
        let n: i64 = sqlx::query_scalar(&format!("SELECT count(*) FROM {t}"))
            .fetch_one(&mut *tx)
            .await
            .unwrap();
        assert_eq!(n, 0, "{t} must be invisible to a role without a policy");
    }
    let err = sqlx::query("INSERT INTO organizations (name, slug) VALUES ('evil', 'evil')")
        .execute(&mut *tx)
        .await
        .expect_err("insert must be rejected by RLS");
    assert!(err.to_string().contains("row-level security"), "{err}");
    tx.rollback().await.unwrap();

    // Proof the rows exist and the role setup was valid.
    assert_eq!(count(&pool, "organizations").await, 2);
    sqlx::query(&format!("DROP OWNED BY {role}")).execute(&pool).await.unwrap();
    sqlx::query(&format!("DROP ROLE {role}")).execute(&pool).await.unwrap();
}

/// Member writes lock the org row FOR SHARE and org deletion FOR UPDATE; the
/// policies must allow that for the current org (and only that org).
#[sqlx::test(migrations = "../../migrations")]
async fn org_row_locks_allowed_only_for_current_org(pool: PgPool) {
    let s = seed(&pool).await;
    // user_a also belongs to org B, so org B rows are visible via the user_id arm.
    sqlx::query("INSERT INTO organization_members (organization_id, user_id, role) VALUES ($1, $2, 'viewer')")
        .bind(s.org_b)
        .bind(s.user_a)
        .execute(&pool)
        .await
        .unwrap();
    let mut tx = with_org(&pool, Some(s.org_a), Some(s.user_a)).await.unwrap();
    for mode in ["FOR SHARE", "FOR UPDATE"] {
        let own: Option<i32> = sqlx::query_scalar(&format!("SELECT 1 FROM organizations WHERE id = $1 {mode}"))
            .bind(s.org_a)
            .fetch_optional(&mut *tx)
            .await
            .unwrap();
        assert_eq!(own, Some(1), "{mode} on the current org");
        let other: Option<i32> = sqlx::query_scalar(&format!("SELECT 1 FROM organizations WHERE id = $1 {mode}"))
            .bind(s.org_b)
            .fetch_optional(&mut *tx)
            .await
            .unwrap();
        assert_eq!(other, None, "{mode} must not lock another org");
    }
    tx.rollback().await.unwrap();
}
