use relaypulse_api::db::{with_org, with_worker};
use sqlx::{PgPool, Row};
use uuid::Uuid;

async fn seed_org(pool: &PgPool, slug: &str) -> Uuid {
    sqlx::query_scalar("INSERT INTO organizations (name, slug) VALUES ($1, $1) RETURNING id")
        .bind(slug)
        .fetch_one(pool)
        .await
        .unwrap()
}

#[sqlx::test(migrations = "../../migrations")]
async fn app_role_cannot_update_or_delete_audit_logs(pool: PgPool) {
    let org = seed_org(&pool, "acme-audit").await;
    let actor_id = Uuid::new_v4();

    // App role can INSERT and SELECT audit_logs (including sequence usage).
    let mut tx = with_org(&pool, Some(org), Some(actor_id)).await.unwrap();
    let inserted_id: i64 = sqlx::query_scalar(
        "INSERT INTO audit_logs \
         (organization_id, actor_id, actor_type, action, resource_type, resource_id, after_state) \
         VALUES ($1, $2, 'user', 'monitor.created', 'monitor', 'mon_1', '{\"name\":\"api\"}'::jsonb) \
         RETURNING id",
    )
    .bind(org)
    .bind(actor_id)
    .fetch_one(&mut *tx)
    .await
    .unwrap();
    assert!(inserted_id >= 1);
    tx.commit().await.unwrap();

    // App role cannot UPDATE audit_logs (42501 insufficient_privilege).
    let mut tx = with_org(&pool, Some(org), Some(actor_id)).await.unwrap();
    let err = sqlx::query("UPDATE audit_logs SET action = 'tampered' WHERE id = $1")
        .bind(inserted_id)
        .execute(&mut *tx)
        .await
        .unwrap_err();
    match err {
        sqlx::Error::Database(d) => assert_eq!(d.code().as_deref(), Some("42501")),
        e => panic!("expected permission denied (42501) on UPDATE, got: {e:?}"),
    }
    tx.rollback().await.unwrap();

    // App role cannot DELETE audit_logs (42501 insufficient_privilege).
    let mut tx = with_org(&pool, Some(org), Some(actor_id)).await.unwrap();
    let err = sqlx::query("DELETE FROM audit_logs WHERE id = $1")
        .bind(inserted_id)
        .execute(&mut *tx)
        .await
        .unwrap_err();
    match err {
        sqlx::Error::Database(d) => assert_eq!(d.code().as_deref(), Some("42501")),
        e => panic!("expected permission denied (42501) on DELETE, got: {e:?}"),
    }
    tx.rollback().await.unwrap();

    // actor_type CHECK constraint rejects invalid values (23514) and accepts 'api_key'.
    let err = sqlx::query(
        "INSERT INTO audit_logs \
         (organization_id, actor_type, action, resource_type, resource_id) \
         VALUES ($1, 'system', 'monitor.deleted', 'monitor', 'mon_1')",
    )
    .bind(org)
    .execute(&pool)
    .await
    .unwrap_err();
    match err {
        sqlx::Error::Database(d) => assert_eq!(d.code().as_deref(), Some("23514")),
        e => panic!("expected check violation (23514) for actor_type, got: {e:?}"),
    }

    sqlx::query(
        "INSERT INTO audit_logs \
         (organization_id, actor_id, actor_type, action, resource_type, resource_id) \
         VALUES ($1, $2, 'api_key', 'delivery.replayed', 'delivery', 'del_1')",
    )
    .bind(org)
    .bind(Uuid::new_v4())
    .execute(&pool)
    .await
    .unwrap();

    // Index idx_audit_logs_org_time must exist.
    let idx_def: Option<String> = sqlx::query_scalar(
        "SELECT indexdef FROM pg_indexes \
         WHERE schemaname = 'public' AND tablename = 'audit_logs' \
         AND indexname = 'idx_audit_logs_org_time'",
    )
    .fetch_optional(&pool)
    .await
    .unwrap();
    let idx_def = idx_def.expect("idx_audit_logs_org_time must exist");
    assert!(idx_def.contains("organization_id"), "{idx_def}");
    assert!(idx_def.contains("created_at"), "{idx_def}");
}

#[sqlx::test(migrations = "../../migrations")]
async fn app_role_sees_only_own_org_audit_logs_and_idempotency(pool: PgPool) {
    let org_a = seed_org(&pool, "org-a-audit").await;
    let org_b = seed_org(&pool, "org-b-audit").await;

    sqlx::query(
        "INSERT INTO audit_logs (organization_id, actor_type, action, resource_type, resource_id) \
         VALUES ($1, 'user', 'org_a.action', 'monitor', 'm1'), \
                ($2, 'user', 'org_b.action', 'monitor', 'm2')",
    )
    .bind(org_a)
    .bind(org_b)
    .execute(&pool)
    .await
    .unwrap();

    sqlx::query(
        "INSERT INTO idempotency_keys (organization_id, key, request_hash, response_status, response_body) \
         VALUES ($1, 'idem-a', 'hash-a', 202, '{\"org\":\"a\"}'::jsonb), \
                ($2, 'idem-b', 'hash-b', 202, '{\"org\":\"b\"}'::jsonb)",
    )
    .bind(org_a)
    .bind(org_b)
    .execute(&pool)
    .await
    .unwrap();

    // App role scoped to org_a sees only org_a rows.
    let mut tx = with_org(&pool, Some(org_a), None).await.unwrap();

    let audit_rows = sqlx::query("SELECT organization_id, action FROM audit_logs")
        .fetch_all(&mut *tx)
        .await
        .unwrap();
    assert_eq!(audit_rows.len(), 1);
    assert_eq!(audit_rows[0].get::<Uuid, _>("organization_id"), org_a);
    assert_eq!(audit_rows[0].get::<String, _>("action"), "org_a.action");

    let idem_rows = sqlx::query("SELECT organization_id, key FROM idempotency_keys")
        .fetch_all(&mut *tx)
        .await
        .unwrap();
    assert_eq!(idem_rows.len(), 1);
    assert_eq!(idem_rows[0].get::<Uuid, _>("organization_id"), org_a);
    assert_eq!(idem_rows[0].get::<String, _>("key"), "idem-a");

    // App role can INSERT and DELETE its own org's idempotency_keys.
    sqlx::query(
        "INSERT INTO idempotency_keys (organization_id, key, request_hash, response_status, response_body) \
         VALUES ($1, 'idem-a2', 'hash-a2', 200, '{}'::jsonb)",
    )
    .bind(org_a)
    .execute(&mut *tx)
    .await
    .unwrap();

    let deleted = sqlx::query("DELETE FROM idempotency_keys WHERE organization_id = $1 AND key = 'idem-a2'")
        .bind(org_a)
        .execute(&mut *tx)
        .await
        .unwrap();
    assert_eq!(deleted.rows_affected(), 1);
    tx.commit().await.unwrap();

    // Cross-org INSERT into audit_logs is blocked by RLS (42501).
    let mut tx = with_org(&pool, Some(org_a), None).await.unwrap();
    let err = sqlx::query(
        "INSERT INTO audit_logs (organization_id, actor_type, action, resource_type, resource_id) \
         VALUES ($1, 'user', 'cross.org', 'monitor', 'm3')",
    )
    .bind(org_b)
    .execute(&mut *tx)
    .await
    .unwrap_err();
    match err {
        sqlx::Error::Database(d) => assert_eq!(d.code().as_deref(), Some("42501")),
        e => panic!("expected RLS violation (42501) on cross-org audit_logs insert, got: {e:?}"),
    }
    tx.rollback().await.unwrap();

    // Cross-org INSERT into idempotency_keys is blocked by RLS (42501).
    let mut tx = with_org(&pool, Some(org_a), None).await.unwrap();
    let err = sqlx::query(
        "INSERT INTO idempotency_keys (organization_id, key, request_hash, response_status, response_body) \
         VALUES ($1, 'idem-cross', 'hash-x', 200, '{}'::jsonb)",
    )
    .bind(org_b)
    .execute(&mut *tx)
    .await
    .unwrap_err();
    match err {
        sqlx::Error::Database(d) => assert_eq!(d.code().as_deref(), Some("42501")),
        e => panic!(
            "expected RLS violation (42501) on cross-org idempotency_keys insert, got: {e:?}"
        ),
    }
    tx.rollback().await.unwrap();

    // App role without org context sees zero rows.
    let mut no_ctx = with_org(&pool, None, None).await.unwrap();
    for table in ["audit_logs", "idempotency_keys"] {
        let n: i64 = sqlx::query_scalar(&format!("SELECT count(*) FROM {table}"))
            .fetch_one(&mut *no_ctx)
            .await
            .unwrap();
        assert_eq!(n, 0, "{table} must be empty without app.org_id");
    }
    no_ctx.rollback().await.unwrap();

    // Worker role can SELECT and UPDATE api_keys across orgs (needed before app.org_id is known).
    let key_id: Uuid = sqlx::query_scalar(
        "INSERT INTO api_keys (organization_id, environment, name, key_prefix, key_hash) \
         VALUES ($1, 'production', 'ci-key', 'rp_live_abc', 'sha256hash_1') RETURNING id",
    )
    .bind(org_a)
    .fetch_one(&pool)
    .await
    .unwrap();

    let mut worker_tx = with_worker(&pool).await.unwrap();
    let fetched_org: Uuid =
        sqlx::query_scalar("SELECT organization_id FROM api_keys WHERE key_hash = 'sha256hash_1'")
            .fetch_one(&mut *worker_tx)
            .await
            .unwrap();
    assert_eq!(fetched_org, org_a);

    let upd = sqlx::query("UPDATE api_keys SET last_used_at = now() WHERE id = $1")
        .bind(key_id)
        .execute(&mut *worker_tx)
        .await
        .unwrap();
    assert_eq!(upd.rows_affected(), 1);
    worker_tx.commit().await.unwrap();
}

#[sqlx::test(migrations = "../../migrations")]
async fn idempotency_pk_enforced(pool: PgPool) {
    let org_a = seed_org(&pool, "org-a-pk").await;
    let org_b = seed_org(&pool, "org-b-pk").await;

    sqlx::query(
        "INSERT INTO idempotency_keys (organization_id, key, request_hash, response_status, response_body) \
         VALUES ($1, 'replay-key-1', 'hash-1', 202, '{\"queued\":1}'::jsonb)",
    )
    .bind(org_a)
    .execute(&pool)
    .await
    .unwrap();

    // Duplicate (organization_id, key) must fail with 23505 unique_violation.
    let err = sqlx::query(
        "INSERT INTO idempotency_keys (organization_id, key, request_hash, response_status, response_body) \
         VALUES ($1, 'replay-key-1', 'hash-2', 202, '{\"queued\":2}'::jsonb)",
    )
    .bind(org_a)
    .execute(&pool)
    .await
    .unwrap_err();
    match err {
        sqlx::Error::Database(d) => assert_eq!(d.code().as_deref(), Some("23505")),
        e => panic!("expected unique violation (23505), got: {e:?}"),
    }

    // Same key in a different organization is allowed.
    sqlx::query(
        "INSERT INTO idempotency_keys (organization_id, key, request_hash, response_status, response_body) \
         VALUES ($1, 'replay-key-1', 'hash-1', 202, '{\"queued\":1}'::jsonb)",
    )
    .bind(org_b)
    .execute(&pool)
    .await
    .unwrap();
}
