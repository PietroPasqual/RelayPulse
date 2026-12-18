mod common;
use axum::http::{Method, StatusCode};
use common::*;
use serde_json::json;
use sqlx::PgPool;
use uuid::Uuid;

async fn role_of(pool: &PgPool, org: Uuid, user: Uuid) -> Option<String> {
    sqlx::query_scalar("SELECT role FROM organization_members WHERE organization_id = $1 AND user_id = $2")
        .bind(org)
        .bind(user)
        .fetch_optional(pool)
        .await
        .unwrap()
}

fn member_uri(org: Uuid, user: Uuid) -> String {
    format!("/api/v1/orgs/{org}/members/{user}")
}

async fn patch(pool: &PgPool, org: Uuid, actor: Uuid, target: Uuid, role: &str) -> Resp {
    send(test_app(pool.clone()), Method::PATCH, &member_uri(org, target), Some(actor), Some(json!({"role": role}))).await
}

#[sqlx::test(migrations = "../../migrations")]
async fn list_members_paginates(pool: PgPool) {
    let org = new_org(&pool).await;
    let viewer = Uuid::new_v4();
    add_member(&pool, org, viewer, "viewer").await;
    for _ in 0..4 {
        add_member(&pool, org, Uuid::new_v4(), "developer").await;
    }
    let mut seen = vec![];
    let mut cursor: Option<String> = None;
    loop {
        let uri = match &cursor {
            Some(c) => format!("/api/v1/orgs/{org}/members?limit=2&cursor={c}"),
            None => format!("/api/v1/orgs/{org}/members?limit=2"),
        };
        let r = send(test_app(pool.clone()), Method::GET, &uri, Some(viewer), None).await;
        assert_eq!(r.status, StatusCode::OK, "{}", r.body);
        for it in r.body["items"].as_array().unwrap() {
            seen.push(it["user_id"].as_str().unwrap().to_string());
            assert!(it["role"].is_string());
        }
        match r.body["next_cursor"].as_str() {
            Some(c) => cursor = Some(c.to_string()),
            None => break,
        }
    }
    seen.sort();
    seen.dedup();
    assert_eq!(seen.len(), 5);
}

#[sqlx::test(migrations = "../../migrations")]
async fn list_members_non_member_404(pool: PgPool) {
    let org = new_org(&pool).await;
    let r = send(test_app(pool), Method::GET, &format!("/api/v1/orgs/{org}/members"), Some(Uuid::new_v4()), None).await;
    r.assert_problem(404);
}

#[sqlx::test(migrations = "../../migrations")]
async fn viewer_cannot_change_roles_403(pool: PgPool) {
    let org = new_org(&pool).await;
    let (viewer, dev) = (Uuid::new_v4(), Uuid::new_v4());
    add_member(&pool, org, viewer, "viewer").await;
    add_member(&pool, org, dev, "developer").await;
    let r = patch(&pool, org, viewer, dev, "admin").await;
    r.assert_problem(403);
    assert_eq!(role_of(&pool, org, dev).await.as_deref(), Some("developer"));
    let r = send(test_app(pool.clone()), Method::DELETE, &member_uri(org, dev), Some(viewer), None).await;
    r.assert_problem(403);
    assert!(role_of(&pool, org, dev).await.is_some());
}

#[sqlx::test(migrations = "../../migrations")]
async fn admin_can_manage_non_owners(pool: PgPool) {
    let org = new_org(&pool).await;
    let (admin, dev) = (Uuid::new_v4(), Uuid::new_v4());
    add_member(&pool, org, admin, "admin").await;
    add_member(&pool, org, dev, "developer").await;
    let r = patch(&pool, org, admin, dev, "viewer").await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert_eq!(r.body["role"], "viewer");
    assert_eq!(role_of(&pool, org, dev).await.as_deref(), Some("viewer"));
    let r = send(test_app(pool.clone()), Method::DELETE, &member_uri(org, dev), Some(admin), None).await;
    assert_eq!(r.status, StatusCode::NO_CONTENT);
    assert!(role_of(&pool, org, dev).await.is_none());
}

#[sqlx::test(migrations = "../../migrations")]
async fn admin_cannot_change_owner_role_403(pool: PgPool) {
    let org = new_org(&pool).await;
    let (admin, owner, owner2) = (Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4());
    add_member(&pool, org, admin, "admin").await;
    add_member(&pool, org, owner, "owner").await;
    add_member(&pool, org, owner2, "owner").await;
    // demote an owner
    patch(&pool, org, admin, owner, "viewer").await.assert_problem(403);
    // promote someone (self) to owner
    patch(&pool, org, admin, admin, "owner").await.assert_problem(403);
    // remove an owner
    send(test_app(pool.clone()), Method::DELETE, &member_uri(org, owner), Some(admin), None).await.assert_problem(403);
    assert_eq!(role_of(&pool, org, owner).await.as_deref(), Some("owner"));
    assert_eq!(role_of(&pool, org, admin).await.as_deref(), Some("admin"));
}

#[sqlx::test(migrations = "../../migrations")]
async fn owner_can_promote_and_demote_owner(pool: PgPool) {
    let org = new_org(&pool).await;
    let (o1, dev) = (Uuid::new_v4(), Uuid::new_v4());
    add_member(&pool, org, o1, "owner").await;
    add_member(&pool, org, dev, "developer").await;
    assert_eq!(patch(&pool, org, o1, dev, "owner").await.status, StatusCode::OK);
    assert_eq!(patch(&pool, org, o1, dev, "admin").await.status, StatusCode::OK);
    assert_eq!(role_of(&pool, org, dev).await.as_deref(), Some("admin"));
}

#[sqlx::test(migrations = "../../migrations")]
async fn last_owner_demotion_409(pool: PgPool) {
    let org = new_org(&pool).await;
    let owner = Uuid::new_v4();
    add_member(&pool, org, owner, "owner").await;
    patch(&pool, org, owner, owner, "admin").await.assert_problem(409);
    assert_eq!(role_of(&pool, org, owner).await.as_deref(), Some("owner"));
    let r = send(test_app(pool.clone()), Method::DELETE, &member_uri(org, owner), Some(owner), None).await;
    r.assert_problem(409);
    assert_eq!(role_of(&pool, org, owner).await.as_deref(), Some("owner"));
}

#[sqlx::test(migrations = "../../migrations")]
async fn concurrent_demotion_of_two_owners_one_succeeds(pool: PgPool) {
    let org = new_org(&pool).await;
    let (a, b) = (Uuid::new_v4(), Uuid::new_v4());
    add_member(&pool, org, a, "owner").await;
    add_member(&pool, org, b, "owner").await;
    // Hold row locks on both owners so that both requests pass authentication
    // (plain reads, role still "owner") and then block at their UPDATE. Releasing
    // the locks makes the two demotions race inside the DB, which is exactly the
    // path the last-owner trigger has to serialize.
    let mut gate = pool.begin().await.unwrap();
    sqlx::query("SELECT user_id FROM organization_members WHERE organization_id = $1 FOR UPDATE")
        .bind(org)
        .fetch_all(&mut *gate)
        .await
        .unwrap();
    let release = async {
        tokio::time::sleep(std::time::Duration::from_millis(400)).await;
        gate.commit().await.unwrap();
    };
    let (r1, r2, ()) = tokio::join!(
        patch(&pool, org, a, b, "viewer"),
        patch(&pool, org, b, a, "viewer"),
        release,
    );
    let mut codes = [r1.status.as_u16(), r2.status.as_u16()];
    codes.sort();
    // The loser was demoted by the winner while its request was in flight, so it is
    // no longer an owner when it gets the owner locks: 403 (it used to surface as 409).
    assert_eq!(codes, [200, 403], "{} / {}", r1.body, r2.body);
    let loser = if r1.status == StatusCode::FORBIDDEN { &r1 } else { &r2 };
    loser.assert_problem(403);
    let owners: i64 = sqlx::query_scalar("SELECT count(*) FROM organization_members WHERE organization_id = $1 AND role = 'owner'")
        .bind(org)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(owners, 1);
}

#[sqlx::test(migrations = "../../migrations")]
async fn malformed_uuid_path_400(pool: PgPool) {
    let org = new_org(&pool).await;
    let owner = Uuid::new_v4();
    add_member(&pool, org, owner, "owner").await;
    let r = send(test_app(pool.clone()), Method::PATCH, &format!("/api/v1/orgs/{org}/members/not-a-uuid"), Some(owner), Some(json!({"role":"viewer"}))).await;
    r.assert_problem(400);
    let r = send(test_app(pool.clone()), Method::DELETE, &format!("/api/v1/orgs/{org}/members/not-a-uuid"), Some(owner), None).await;
    r.assert_problem(400);
    let r = send(test_app(pool.clone()), Method::GET, "/api/v1/orgs/not-a-uuid/members", Some(owner), None).await;
    r.assert_problem(400);
    let r = send(test_app(pool), Method::DELETE, "/api/v1/orgs/not-a-uuid", Some(owner), None).await;
    r.assert_problem(400);
}

/// Invalid UTF-8 after percent-decoding is a client error, not a 500.
#[sqlx::test(migrations = "../../migrations")]
async fn invalid_utf8_path_400(pool: PgPool) {
    let org = new_org(&pool).await;
    let owner = Uuid::new_v4();
    add_member(&pool, org, owner, "owner").await;
    let r = send(test_app(pool.clone()), Method::GET, "/api/v1/orgs/%FF/members", Some(owner), None).await;
    r.assert_problem(400);
    let r = send(test_app(pool.clone()), Method::DELETE, &format!("/api/v1/orgs/{org}/members/%FF"), Some(owner), None).await;
    r.assert_problem(400);
    let r = send(test_app(pool.clone()), Method::PATCH, &format!("/api/v1/orgs/{org}/members/%FF"), Some(owner), Some(json!({"role":"viewer"}))).await;
    r.assert_problem(400);
    let r = send(test_app(pool), Method::DELETE, "/api/v1/orgs/%FF", Some(owner), None).await;
    r.assert_problem(400);
}

#[sqlx::test(migrations = "../../migrations")]
async fn bad_role_value_400(pool: PgPool) {
    let org = new_org(&pool).await;
    let (owner, dev) = (Uuid::new_v4(), Uuid::new_v4());
    add_member(&pool, org, owner, "owner").await;
    add_member(&pool, org, dev, "developer").await;
    patch(&pool, org, owner, dev, "superuser").await.assert_problem(400);
    let r = send_raw(test_app(pool.clone()), Method::PATCH, &member_uri(org, dev), Some(owner), Some("{oops".into())).await;
    r.assert_problem(400);
    assert_eq!(role_of(&pool, org, dev).await.as_deref(), Some("developer"));
}

#[sqlx::test(migrations = "../../migrations")]
async fn unknown_target_member_404(pool: PgPool) {
    let org = new_org(&pool).await;
    let owner = Uuid::new_v4();
    add_member(&pool, org, owner, "owner").await;
    patch(&pool, org, owner, Uuid::new_v4(), "viewer").await.assert_problem(404);
    let r = send(test_app(pool), Method::DELETE, &member_uri(org, Uuid::new_v4()), Some(owner), None).await;
    r.assert_problem(404);
}

#[sqlx::test(migrations = "../../migrations")]
async fn cross_org_member_management_404(pool: PgPool) {
    let org = new_org(&pool).await;
    let other = new_org(&pool).await;
    let (owner, attacker, victim) = (Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4());
    add_member(&pool, org, owner, "owner").await;
    add_member(&pool, other, attacker, "owner").await;
    add_member(&pool, org, victim, "developer").await;
    patch(&pool, org, attacker, victim, "viewer").await.assert_problem(404);
    assert_eq!(role_of(&pool, org, victim).await.as_deref(), Some("developer"));
}

#[sqlx::test(migrations = "../../migrations")]
async fn sole_owner_demote_self_409_checked_in_code(pool: PgPool) {
    let org = new_org(&pool).await;
    let (owner, dev) = (Uuid::new_v4(), Uuid::new_v4());
    add_member(&pool, org, owner, "owner").await;
    add_member(&pool, org, dev, "developer").await;
    let r = patch(&pool, org, owner, owner, "admin").await;
    r.assert_problem(409);
    assert_eq!(r.body["detail"], "organization must keep at least one owner");
    let r = send(test_app(pool.clone()), Method::DELETE, &member_uri(org, owner), Some(owner), None).await;
    r.assert_problem(409);
    assert_eq!(r.body["detail"], "organization must keep at least one owner");
    assert_eq!(role_of(&pool, org, owner).await.as_deref(), Some("owner"));
}

#[sqlx::test(migrations = "../../migrations")]
async fn owner_demotes_self_when_second_owner_exists_200(pool: PgPool) {
    let org = new_org(&pool).await;
    let (a, b) = (Uuid::new_v4(), Uuid::new_v4());
    add_member(&pool, org, a, "owner").await;
    add_member(&pool, org, b, "owner").await;
    let r = patch(&pool, org, a, a, "admin").await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert_eq!(role_of(&pool, org, a).await.as_deref(), Some("admin"));
    assert_eq!(role_of(&pool, org, b).await.as_deref(), Some("owner"));
}

/// With the DB trigger removed, the in-code check alone must still return 409.
#[sqlx::test(migrations = "../../migrations")]
async fn code_side_owner_check_works_without_trigger(pool: PgPool) {
    sqlx::query("DROP TRIGGER enforce_min_one_owner ON organization_members")
        .execute(&pool)
        .await
        .unwrap();
    let org = new_org(&pool).await;
    let (owner, dev) = (Uuid::new_v4(), Uuid::new_v4());
    add_member(&pool, org, owner, "owner").await;
    add_member(&pool, org, dev, "developer").await;
    patch(&pool, org, owner, owner, "admin").await.assert_problem(409);
    send(test_app(pool.clone()), Method::DELETE, &member_uri(org, owner), Some(owner), None).await.assert_problem(409);
    assert_eq!(role_of(&pool, org, owner).await.as_deref(), Some("owner"));
}

/// IDOR: an admin of org A addressing a user who only exists in org B through
/// A's org-scoped route must get 404 and leave B's row untouched.
#[sqlx::test(migrations = "../../migrations")]
async fn cross_org_target_idor_404_and_row_unchanged(pool: PgPool) {
    let (org_a, org_b) = (new_org(&pool).await, new_org(&pool).await);
    let (m, t, b_owner) = (Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4());
    add_member(&pool, org_a, m, "admin").await;
    add_member(&pool, org_b, b_owner, "owner").await;
    add_member(&pool, org_b, t, "developer").await;

    patch(&pool, org_a, m, t, "viewer").await.assert_problem(404);
    assert_eq!(role_of(&pool, org_b, t).await.as_deref(), Some("developer"));
    let r = send(test_app(pool.clone()), Method::DELETE, &member_uri(org_a, t), Some(m), None).await;
    r.assert_problem(404);
    assert_eq!(role_of(&pool, org_b, t).await.as_deref(), Some("developer"));
    assert_eq!(role_of(&pool, org_a, t).await, None);
}

/// Waits (polling pg_stat_activity, no fixed sleep) until some backend is blocked on a lock.
async fn wait_for_lock_waiter(pool: &PgPool) {
    wait_for_lock_waiters(pool, 1).await
}

/// Waits until at least `want` backends are blocked on a lock.
async fn wait_for_lock_waiters(pool: &PgPool, want: i64) {
    for _ in 0..500 {
        let n: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM pg_stat_activity WHERE datname = current_database() AND wait_event_type = 'Lock'",
        )
        .fetch_one(pool)
        .await
        .unwrap();
        if n >= want {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    panic!("no request ever blocked on a lock");
}

/// X (owner) is demoted by another owner after X's request authenticated but
/// before it locks the owner set. X must not then be able to demote Z.
#[sqlx::test(migrations = "../../migrations")]
async fn owner_demoted_mid_request_cannot_demote_other_owner(pool: PgPool) {
    let org = new_org(&pool).await;
    let (x, y, z) = (Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4());
    for u in [x, y, z] {
        add_member(&pool, org, u, "owner").await;
    }
    // The gate holds the owner row locks, so X's request authenticates (plain
    // reads: still an owner) and then blocks in lock_owners. Meanwhile Y demotes X.
    let mut gate = pool.begin().await.unwrap();
    sqlx::query("SELECT user_id FROM organization_members WHERE organization_id = $1 AND role = 'owner' FOR UPDATE")
        .bind(org)
        .fetch_all(&mut *gate)
        .await
        .unwrap();
    sqlx::query("UPDATE organization_members SET role = 'admin' WHERE organization_id = $1 AND user_id = $2")
        .bind(org)
        .bind(x)
        .execute(&mut *gate)
        .await
        .unwrap();
    let req = tokio::spawn({
        let pool = pool.clone();
        async move { patch(&pool, org, x, z, "viewer").await }
    });
    wait_for_lock_waiter(&pool).await;
    gate.commit().await.unwrap();
    let r = req.await.unwrap();
    r.assert_problem(403);
    assert_eq!(role_of(&pool, org, x).await.as_deref(), Some("admin"));
    assert_eq!(role_of(&pool, org, z).await.as_deref(), Some("owner"));

    // Same for removal.
    let mut gate = pool.begin().await.unwrap();
    sqlx::query("SELECT user_id FROM organization_members WHERE organization_id = $1 AND role = 'owner' FOR UPDATE")
        .bind(org)
        .fetch_all(&mut *gate)
        .await
        .unwrap();
    sqlx::query("UPDATE organization_members SET role = 'admin' WHERE organization_id = $1 AND user_id = $2")
        .bind(org)
        .bind(y)
        .execute(&mut *gate)
        .await
        .unwrap();
    add_member_in(&mut gate, org, Uuid::new_v4(), "owner").await;
    let req = tokio::spawn({
        let pool = pool.clone();
        async move { send(test_app(pool.clone()), Method::DELETE, &member_uri(org, z), Some(y), None).await }
    });
    wait_for_lock_waiter(&pool).await;
    gate.commit().await.unwrap();
    req.await.unwrap().assert_problem(403);
    assert_eq!(role_of(&pool, org, z).await.as_deref(), Some("owner"));
}

async fn add_member_in(tx: &mut sqlx::PgConnection, org: Uuid, user: Uuid, role: &str) {
    sqlx::query("INSERT INTO organization_members (organization_id, user_id, role) VALUES ($1, $2, $3)")
        .bind(org)
        .bind(user)
        .bind(role)
        .execute(tx)
        .await
        .unwrap();
}

/// A member PATCH racing an org DELETE used to deadlock (40P01) and the loser got 500.
/// Row locks are held on the owners so both requests authenticate and then queue:
/// the PATCH first (it will get the owner locks first), the DELETE second. The
/// non-owner target sorts before the owner so the cascade delete locks it first.
#[sqlx::test(migrations = "../../migrations")]
async fn member_patch_racing_org_delete_never_500(pool: PgPool) {
    let org = new_org(&pool).await;
    let (dev, owner) = (Uuid::from_u128(1), Uuid::from_u128(2));
    add_member(&pool, org, dev, "developer").await;
    add_member(&pool, org, owner, "owner").await;

    let mut gate = pool.begin().await.unwrap();
    sqlx::query("SELECT user_id FROM organization_members WHERE organization_id = $1 AND role = 'owner' FOR UPDATE")
        .bind(org)
        .fetch_all(&mut *gate)
        .await
        .unwrap();
    let patch_req = tokio::spawn({
        let pool = pool.clone();
        async move { patch(&pool, org, owner, dev, "viewer").await }
    });
    wait_for_lock_waiters(&pool, 1).await;
    let delete_req = tokio::spawn({
        let pool = pool.clone();
        async move { send(test_app(pool), Method::DELETE, &format!("/api/v1/orgs/{org}"), Some(owner), None).await }
    });
    wait_for_lock_waiters(&pool, 2).await;
    gate.commit().await.unwrap();
    let (p, d) = (patch_req.await.unwrap(), delete_req.await.unwrap());

    assert!([200, 404, 503].contains(&p.status.as_u16()), "patch: {} {}", p.status, p.body);
    assert!([204, 404, 503].contains(&d.status.as_u16()), "delete: {} {}", d.status, d.body);
    if p.status.as_u16() == 503 || d.status.as_u16() == 503 {
        // retryable outcome: the loser did nothing
    } else {
        let orgs: i64 = sqlx::query_scalar("SELECT count(*) FROM organizations WHERE id = $1")
            .bind(org)
            .fetch_one(&pool)
            .await
            .unwrap();
        let members: i64 = sqlx::query_scalar("SELECT count(*) FROM organization_members WHERE organization_id = $1")
            .bind(org)
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!((orgs, members), (0, 0), "org delete must win cleanly");
    }
}

async fn post_member(pool: &PgPool, org: Uuid, actor: Uuid, user: Uuid, role: &str) -> Resp {
    send(
        test_app(pool.clone()),
        Method::POST,
        &format!("/api/v1/orgs/{org}/members"),
        Some(actor),
        Some(json!({"user_id": user, "role": role})),
    )
    .await
}

#[sqlx::test(migrations = "../../migrations")]
async fn owner_adds_member_201(pool: PgPool) {
    let org = new_org(&pool).await;
    let owner = Uuid::new_v4();
    add_member(&pool, org, owner, "owner").await;
    let newbie = Uuid::new_v4();
    let r = post_member(&pool, org, owner, newbie, "developer").await;
    assert_eq!(r.status, StatusCode::CREATED);
    assert_eq!(role_of(&pool, org, newbie).await.as_deref(), Some("developer"));
}

#[sqlx::test(migrations = "../../migrations")]
async fn admin_adds_non_owner_201_but_not_owner_403(pool: PgPool) {
    let org = new_org(&pool).await;
    let admin = Uuid::new_v4();
    add_member(&pool, org, admin, "admin").await;
    let ok = Uuid::new_v4();
    assert_eq!(post_member(&pool, org, admin, ok, "viewer").await.status, StatusCode::CREATED);
    let denied = Uuid::new_v4();
    let r = post_member(&pool, org, admin, denied, "owner").await;
    r.assert_problem(403);
    assert_eq!(role_of(&pool, org, denied).await, None);
}

#[sqlx::test(migrations = "../../migrations")]
async fn viewer_cannot_add_members_403(pool: PgPool) {
    let org = new_org(&pool).await;
    let viewer = Uuid::new_v4();
    add_member(&pool, org, viewer, "viewer").await;
    let r = post_member(&pool, org, viewer, Uuid::new_v4(), "viewer").await;
    r.assert_problem(403);
}

#[sqlx::test(migrations = "../../migrations")]
async fn adding_existing_member_409(pool: PgPool) {
    let org = new_org(&pool).await;
    let owner = Uuid::new_v4();
    add_member(&pool, org, owner, "owner").await;
    let r = post_member(&pool, org, owner, owner, "admin").await;
    r.assert_problem(409);
    assert_eq!(role_of(&pool, org, owner).await.as_deref(), Some("owner"));
}

#[sqlx::test(migrations = "../../migrations")]
async fn add_member_bad_role_400(pool: PgPool) {
    let org = new_org(&pool).await;
    let owner = Uuid::new_v4();
    add_member(&pool, org, owner, "owner").await;
    let r = post_member(&pool, org, owner, Uuid::new_v4(), "superuser").await;
    r.assert_problem(400);
}
