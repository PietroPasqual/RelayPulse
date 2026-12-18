use sqlx::PgPool;
use std::time::Duration;
use uuid::Uuid;

async fn new_org(pool: &PgPool, slug: &str) -> Uuid {
    sqlx::query_scalar("INSERT INTO organizations (name, slug) VALUES ($1, $1) RETURNING id")
        .bind(slug)
        .fetch_one(pool)
        .await
        .unwrap()
}

async fn add_member(pool: &PgPool, org: Uuid, role: &str) -> Uuid {
    let user = Uuid::new_v4();
    sqlx::query("INSERT INTO organization_members (organization_id, user_id, role) VALUES ($1, $2, $3)")
        .bind(org)
        .bind(user)
        .bind(role)
        .execute(pool)
        .await
        .unwrap();
    user
}

fn is_last_owner_err(e: &sqlx::Error) -> bool {
    matches!(e, sqlx::Error::Database(d) if d.code().as_deref() == Some("P0001") && d.message() == "last_owner_required")
}

#[sqlx::test(migrations = "../../migrations")]
async fn duplicate_slug_rejected(pool: PgPool) {
    new_org(&pool, "acme").await;
    let err = sqlx::query("INSERT INTO organizations (name, slug) VALUES ('Other', 'acme')")
        .execute(&pool)
        .await
        .unwrap_err();
    match err {
        sqlx::Error::Database(d) => assert_eq!(d.code().as_deref(), Some("23505")),
        e => panic!("unexpected error: {e:?}"),
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn invalid_role_rejected(pool: PgPool) {
    let org = new_org(&pool, "acme").await;
    let err = sqlx::query("INSERT INTO organization_members (organization_id, user_id, role) VALUES ($1, $2, 'god')")
        .bind(org)
        .bind(Uuid::new_v4())
        .execute(&pool)
        .await
        .unwrap_err();
    match err {
        sqlx::Error::Database(d) => assert_eq!(d.code().as_deref(), Some("23514")),
        e => panic!("unexpected error: {e:?}"),
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn cannot_delete_last_owner(pool: PgPool) {
    let org = new_org(&pool, "acme").await;
    let owner = add_member(&pool, org, "owner").await;
    add_member(&pool, org, "admin").await;
    let err = sqlx::query("DELETE FROM organization_members WHERE organization_id = $1 AND user_id = $2")
        .bind(org)
        .bind(owner)
        .execute(&pool)
        .await
        .unwrap_err();
    assert!(is_last_owner_err(&err), "{err:?}");
}

#[sqlx::test(migrations = "../../migrations")]
async fn cannot_demote_last_owner(pool: PgPool) {
    let org = new_org(&pool, "acme").await;
    let owner = add_member(&pool, org, "owner").await;
    let err = sqlx::query("UPDATE organization_members SET role = 'admin' WHERE organization_id = $1 AND user_id = $2")
        .bind(org)
        .bind(owner)
        .execute(&pool)
        .await
        .unwrap_err();
    assert!(is_last_owner_err(&err), "{err:?}");
}

#[sqlx::test(migrations = "../../migrations")]
async fn can_demote_when_second_owner_exists(pool: PgPool) {
    let org = new_org(&pool, "acme").await;
    let a = add_member(&pool, org, "owner").await;
    add_member(&pool, org, "owner").await;
    sqlx::query("UPDATE organization_members SET role = 'admin' WHERE organization_id = $1 AND user_id = $2")
        .bind(org)
        .bind(a)
        .execute(&pool)
        .await
        .unwrap();
    let owners: i64 = sqlx::query_scalar("SELECT count(*) FROM organization_members WHERE organization_id = $1 AND role = 'owner'")
        .bind(org)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(owners, 1);
}

#[sqlx::test(migrations = "../../migrations")]
async fn deleting_org_cascades_even_with_single_owner(pool: PgPool) {
    let org = new_org(&pool, "acme").await;
    add_member(&pool, org, "owner").await;
    sqlx::query("DELETE FROM organizations WHERE id = $1").bind(org).execute(&pool).await.unwrap();
    let n: i64 = sqlx::query_scalar("SELECT count(*) FROM organization_members WHERE organization_id = $1")
        .bind(org)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(n, 0);
}

#[sqlx::test(migrations = "../../migrations")]
async fn concurrent_demotion_of_two_owners_leaves_one(pool: PgPool) {
    let org = new_org(&pool, "acme").await;
    let a = add_member(&pool, org, "owner").await;
    let b = add_member(&pool, org, "owner").await;
    const Q: &str = "UPDATE organization_members SET role = 'admin' WHERE organization_id = $1 AND user_id = $2";

    // tx1 demotes A and holds its transaction open; tx2 demotes B meanwhile and must
    // block on the owner-row locks until tx1 commits, then see only one owner left.
    let mut tx1 = pool.begin().await.unwrap();
    sqlx::query(Q).bind(org).bind(a).execute(&mut *tx1).await.unwrap();

    let pool2 = pool.clone();
    let t2 = tokio::spawn(async move {
        let mut tx2 = pool2.begin().await.unwrap();
        let r = sqlx::query(Q).bind(org).bind(b).execute(&mut *tx2).await;
        match r {
            Ok(_) => {
                tx2.commit().await.unwrap();
                Ok(())
            }
            Err(e) => Err(e),
        }
    });
    tokio::time::sleep(Duration::from_millis(300)).await;
    tx1.commit().await.unwrap();
    let r2 = t2.await.unwrap();

    let err = r2.expect_err("second demotion must fail");
    assert!(is_last_owner_err(&err), "{err:?}");
    let owners: i64 = sqlx::query_scalar("SELECT count(*) FROM organization_members WHERE organization_id = $1 AND role = 'owner'")
        .bind(org)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(owners, 1);
}
