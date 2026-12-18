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

async fn insert_endpoint(pool: &PgPool, org_id: Uuid, url: &str, status: &str) -> Uuid {
    sqlx::query_scalar(
        "INSERT INTO webhook_endpoints \
         (organization_id, environment, url, subscribed_events, secret_encrypted, status) \
         VALUES ($1, 'production', $2, ARRAY['incident.opened'], $3, $4) RETURNING id",
    )
    .bind(org_id)
    .bind(url)
    .bind(b"encrypted-secret".as_slice())
    .bind(status)
    .fetch_one(pool)
    .await
    .unwrap()
}

async fn insert_event(pool: &PgPool, org_id: Uuid, event_type: &str) -> Uuid {
    sqlx::query_scalar(
        "INSERT INTO webhook_events (organization_id, environment, type, payload) \
         VALUES ($1, 'production', $2, '{\"id\":\"evt_1\"}'::jsonb) RETURNING id",
    )
    .bind(org_id)
    .bind(event_type)
    .fetch_one(pool)
    .await
    .unwrap()
}

async fn insert_delivery(
    pool: &PgPool,
    org_id: Uuid,
    event_id: Uuid,
    endpoint_id: Uuid,
    status: &str,
) -> Uuid {
    sqlx::query_scalar(
        "INSERT INTO webhook_deliveries (organization_id, event_id, endpoint_id, status) \
         VALUES ($1, $2, $3, $4) RETURNING id",
    )
    .bind(org_id)
    .bind(event_id)
    .bind(endpoint_id)
    .bind(status)
    .fetch_one(pool)
    .await
    .unwrap()
}

#[sqlx::test(migrations = "../../migrations")]
async fn idx_webhook_deliveries_queue_constraints(pool: PgPool) {
    let org = seed_org(&pool, "acme").await;
    let ep = insert_endpoint(&pool, org, "https://hooks.example.com/wh", "active").await;
    let evt = insert_event(&pool, org, "incident.opened").await;

    // Invalid delivery status must be rejected (23514 check_violation).
    let err = sqlx::query(
        "INSERT INTO webhook_deliveries (organization_id, event_id, endpoint_id, status) \
         VALUES ($1, $2, $3, 'unknown')",
    )
    .bind(org)
    .bind(evt)
    .bind(ep)
    .execute(&pool)
    .await
    .unwrap_err();
    match err {
        sqlx::Error::Database(d) => assert_eq!(d.code().as_deref(), Some("23514")),
        e => panic!("expected check violation (23514), got: {e:?}"),
    }

    // Invalid endpoint status must also be rejected.
    let err = sqlx::query(
        "INSERT INTO webhook_endpoints \
         (organization_id, environment, url, secret_encrypted, status) \
         VALUES ($1, 'production', 'https://hooks.example.com/bad', $2, 'broken')",
    )
    .bind(org)
    .bind(b"sec".as_slice())
    .execute(&pool)
    .await
    .unwrap_err();
    match err {
        sqlx::Error::Database(d) => assert_eq!(d.code().as_deref(), Some("23514")),
        e => panic!("expected check violation (23514), got: {e:?}"),
    }

    // All valid delivery statuses must be accepted.
    for status in [
        "pending",
        "processing",
        "retrying",
        "delivered",
        "dead_letter",
    ] {
        insert_delivery(&pool, org, evt, ep, status).await;
    }
    let count: i64 =
        sqlx::query_scalar("SELECT count(*) FROM webhook_deliveries WHERE organization_id = $1")
            .bind(org)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(count, 5);

    // Partial queue index and supporting indexes must exist.
    let idx_def: Option<String> = sqlx::query_scalar(
        "SELECT indexdef FROM pg_indexes \
         WHERE schemaname = 'public' AND tablename = 'webhook_deliveries' \
         AND indexname = 'idx_webhook_deliveries_queue'",
    )
    .fetch_optional(&pool)
    .await
    .unwrap();
    let idx_def = idx_def.expect("idx_webhook_deliveries_queue must exist");
    assert!(idx_def.contains("next_attempt_at"), "{idx_def}");
    assert!(idx_def.contains("pending"), "{idx_def}");
    assert!(idx_def.contains("retrying"), "{idx_def}");
}

#[sqlx::test(migrations = "../../migrations")]
async fn app_role_sees_only_own_org_webhooks(pool: PgPool) {
    let org_a = seed_org(&pool, "org-a").await;
    let org_b = seed_org(&pool, "org-b").await;

    let ep_a = insert_endpoint(&pool, org_a, "https://a.example.com/wh", "active").await;
    let ep_b = insert_endpoint(&pool, org_b, "https://b.example.com/wh", "active").await;

    let evt_a = insert_event(&pool, org_a, "incident.opened").await;
    let evt_b = insert_event(&pool, org_b, "incident.resolved").await;

    let del_a = insert_delivery(&pool, org_a, evt_a, ep_a, "pending").await;
    let del_b = insert_delivery(&pool, org_b, evt_b, ep_b, "pending").await;

    sqlx::query(
        "INSERT INTO webhook_delivery_attempts \
         (organization_id, delivery_id, attempt_number, response_status, latency_ms) \
         VALUES ($1, $2, 1, 200, 45), ($3, $4, 1, 500, 120)",
    )
    .bind(org_a)
    .bind(del_a)
    .bind(org_b)
    .bind(del_b)
    .execute(&pool)
    .await
    .unwrap();

    // App role scoped to org_a sees only org_a rows across all 4 tables.
    let mut tx = with_org(&pool, Some(org_a), None).await.unwrap();

    let ep_rows = sqlx::query("SELECT id, organization_id FROM webhook_endpoints")
        .fetch_all(&mut *tx)
        .await
        .unwrap();
    assert_eq!(ep_rows.len(), 1);
    assert_eq!(ep_rows[0].get::<Uuid, _>("id"), ep_a);
    assert_eq!(ep_rows[0].get::<Uuid, _>("organization_id"), org_a);

    let evt_rows = sqlx::query("SELECT id, organization_id FROM webhook_events")
        .fetch_all(&mut *tx)
        .await
        .unwrap();
    assert_eq!(evt_rows.len(), 1);
    assert_eq!(evt_rows[0].get::<Uuid, _>("id"), evt_a);

    let del_rows = sqlx::query("SELECT id, organization_id FROM webhook_deliveries")
        .fetch_all(&mut *tx)
        .await
        .unwrap();
    assert_eq!(del_rows.len(), 1);
    assert_eq!(del_rows[0].get::<Uuid, _>("id"), del_a);

    let att_rows = sqlx::query("SELECT delivery_id, organization_id FROM webhook_delivery_attempts")
        .fetch_all(&mut *tx)
        .await
        .unwrap();
    assert_eq!(att_rows.len(), 1);
    assert_eq!(att_rows[0].get::<Uuid, _>("delivery_id"), del_a);

    // App role cannot insert directly into webhook_delivery_attempts.
    let err = sqlx::query(
        "INSERT INTO webhook_delivery_attempts (organization_id, delivery_id, attempt_number) \
         VALUES ($1, $2, 2)",
    )
    .bind(org_a)
    .bind(del_a)
    .execute(&mut *tx)
    .await
    .unwrap_err();
    match err {
        sqlx::Error::Database(d) => assert_eq!(d.code().as_deref(), Some("42501")),
        e => panic!("expected permission denied (42501), got: {e:?}"),
    }
    tx.rollback().await.unwrap();

    // App role without org context sees zero rows.
    let mut no_ctx = with_org(&pool, None, None).await.unwrap();
    for table in [
        "webhook_endpoints",
        "webhook_events",
        "webhook_deliveries",
        "webhook_delivery_attempts",
    ] {
        let n: i64 = sqlx::query_scalar(&format!("SELECT count(*) FROM {table}"))
            .fetch_one(&mut *no_ctx)
            .await
            .unwrap();
        assert_eq!(n, 0, "{table} must be empty without app.org_id");
    }
    no_ctx.rollback().await.unwrap();
}

#[sqlx::test(migrations = "../../migrations")]
async fn worker_can_claim_and_record_attempts(pool: PgPool) {
    let org_a = seed_org(&pool, "org-a").await;
    let org_b = seed_org(&pool, "org-b").await;

    let ep_a = insert_endpoint(&pool, org_a, "https://a.example.com/wh", "active").await;
    let ep_b = insert_endpoint(&pool, org_b, "https://b.example.com/wh", "active").await;

    let evt_a = insert_event(&pool, org_a, "incident.opened").await;
    let evt_b = insert_event(&pool, org_b, "monitor.degraded").await;

    let del_a = insert_delivery(&pool, org_a, evt_a, ep_a, "pending").await;
    let _del_b = insert_delivery(&pool, org_b, evt_b, ep_b, "pending").await;

    let mut tx = with_worker(&pool).await.unwrap();

    // Worker sees deliveries across both orgs and can claim with FOR UPDATE SKIP LOCKED.
    let claimed = sqlx::query(
        "SELECT id, organization_id FROM webhook_deliveries \
         WHERE status IN ('pending', 'retrying') AND next_attempt_at <= now() \
         ORDER BY next_attempt_at ASC \
         FOR UPDATE SKIP LOCKED",
    )
    .fetch_all(&mut *tx)
    .await
    .unwrap();
    assert_eq!(claimed.len(), 2);

    // Worker updates delivery lease, records an attempt, and marks delivered.
    let upd = sqlx::query(
        "UPDATE webhook_deliveries \
         SET status = 'processing', locked_until = now() + interval '60 seconds', updated_at = now() \
         WHERE id = $1",
    )
    .bind(del_a)
    .execute(&mut *tx)
    .await
    .unwrap();
    assert_eq!(upd.rows_affected(), 1);

    let attempt_id: i64 = sqlx::query_scalar(
        "INSERT INTO webhook_delivery_attempts \
         (organization_id, delivery_id, attempt_number, request_headers, response_status, latency_ms) \
         VALUES ($1, $2, 1, '{\"X-RelayPulse-Event\":\"incident.opened\"}'::jsonb, 200, 38) \
         RETURNING id",
    )
    .bind(org_a)
    .bind(del_a)
    .fetch_one(&mut *tx)
    .await
    .unwrap();
    assert!(attempt_id >= 1);

    sqlx::query(
        "UPDATE webhook_deliveries \
         SET status = 'delivered', attempt_count = 1, locked_until = NULL, \
             last_http_status = 200, last_latency_ms = 38, updated_at = now() \
         WHERE id = $1",
    )
    .bind(del_a)
    .execute(&mut *tx)
    .await
    .unwrap();

    sqlx::query("UPDATE webhook_endpoints SET consecutive_dlq_count = 0 WHERE id = $1")
        .bind(ep_a)
        .execute(&mut *tx)
        .await
        .unwrap();

    tx.commit().await.unwrap();

    let status: String =
        sqlx::query_scalar("SELECT status FROM webhook_deliveries WHERE id = $1")
            .bind(del_a)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(status, "delivered");
}

#[sqlx::test(migrations = "../../migrations")]
async fn invalid_endpoint_status_rejected(pool: PgPool) {
    let org = seed_org(&pool, "acme").await;

    for bad_status in ["disabled", "unknown", "deleted", ""] {
        let err = sqlx::query(
            "INSERT INTO webhook_endpoints \
             (organization_id, environment, url, secret_encrypted, status) \
             VALUES ($1, 'production', 'https://hooks.example.com/wh', $2, $3)",
        )
        .bind(org)
        .bind(b"secret".as_slice())
        .bind(bad_status)
        .execute(&pool)
        .await
        .unwrap_err();
        match err {
            sqlx::Error::Database(d) => assert_eq!(d.code().as_deref(), Some("23514")),
            e => panic!("expected check violation (23514) for {bad_status}, got: {e:?}"),
        }
    }

    for valid_status in ["active", "paused", "auto_disabled"] {
        insert_endpoint(
            &pool,
            org,
            &format!("https://hooks.example.com/{valid_status}"),
            valid_status,
        )
        .await;
    }

    let count: i64 =
        sqlx::query_scalar("SELECT count(*) FROM webhook_endpoints WHERE organization_id = $1")
            .bind(org)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(count, 3);
}
