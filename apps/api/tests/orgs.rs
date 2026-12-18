mod common;
use axum::http::{Method, StatusCode};
use common::*;
use serde_json::json;
use sqlx::PgPool;
use uuid::Uuid;

#[sqlx::test(migrations = "../../migrations")]
async fn create_org_makes_caller_owner(pool: PgPool) {
    let user = Uuid::new_v4();
    let r = send(
        test_app(pool.clone()),
        Method::POST,
        "/api/v1/orgs",
        Some(user),
        Some(json!({"name": "Acme", "slug": "acme-inc"})),
    )
    .await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.body);
    assert_eq!(r.body["slug"], "acme-inc");
    assert_eq!(r.body["name"], "Acme");
    let org: Uuid = r.body["id"].as_str().unwrap().parse().unwrap();
    let role: String = sqlx::query_scalar(
        "SELECT role FROM organization_members WHERE organization_id = $1 AND user_id = $2",
    )
    .bind(org)
    .bind(user)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(role, "owner");
}

#[sqlx::test(migrations = "../../migrations")]
async fn duplicate_slug_409_problem_json(pool: PgPool) {
    let body = json!({"name": "Acme", "slug": "acme-inc"});
    let r1 = send(test_app(pool.clone()), Method::POST, "/api/v1/orgs", Some(Uuid::new_v4()), Some(body.clone())).await;
    assert_eq!(r1.status, StatusCode::CREATED);
    let r2 = send(test_app(pool.clone()), Method::POST, "/api/v1/orgs", Some(Uuid::new_v4()), Some(body)).await;
    r2.assert_problem(409);
    let n: i64 = sqlx::query_scalar("SELECT count(*) FROM organizations").fetch_one(&pool).await.unwrap();
    assert_eq!(n, 1);
}

#[sqlx::test(migrations = "../../migrations")]
async fn invalid_slug_400(pool: PgPool) {
    let long = "a".repeat(41);
    for slug in ["ab", "Has-Upper", "has_underscore", "with space", "", long.as_str()] {
        let r = send(
            test_app(pool.clone()),
            Method::POST,
            "/api/v1/orgs",
            Some(Uuid::new_v4()),
            Some(json!({"name": "Acme", "slug": slug})),
        )
        .await;
        r.assert_problem(400);
    }
    // invalid names
    for name in ["".to_string(), "   ".to_string(), "n".repeat(101)] {
        let r = send(
            test_app(pool.clone()),
            Method::POST,
            "/api/v1/orgs",
            Some(Uuid::new_v4()),
            Some(json!({"name": name, "slug": "valid-slug"})),
        )
        .await;
        r.assert_problem(400);
    }
    let n: i64 = sqlx::query_scalar("SELECT count(*) FROM organizations").fetch_one(&pool).await.unwrap();
    assert_eq!(n, 0);
}

#[sqlx::test(migrations = "../../migrations")]
async fn invalid_json_body_is_400_problem_json(pool: PgPool) {
    let r = send_raw(test_app(pool.clone()), Method::POST, "/api/v1/orgs", Some(Uuid::new_v4()), Some("{not json".into())).await;
    r.assert_problem(400);
    let r = send(test_app(pool), Method::POST, "/api/v1/orgs", Some(Uuid::new_v4()), Some(json!({"name": "x"}))).await;
    r.assert_problem(400);
}

#[sqlx::test(migrations = "../../migrations")]
async fn method_not_allowed_is_problem_json(pool: PgPool) {
    let r = send(test_app(pool), Method::PUT, "/api/v1/orgs", Some(Uuid::new_v4()), None).await;
    r.assert_problem(405);
}

#[sqlx::test(migrations = "../../migrations")]
async fn orgs_require_auth(pool: PgPool) {
    let r = send(test_app(pool.clone()), Method::GET, "/api/v1/orgs", None, None).await;
    r.assert_problem(401);
    let r = send(test_app(pool), Method::POST, "/api/v1/orgs", None, Some(json!({"name":"a","slug":"abc"}))).await;
    r.assert_problem(401);
}

#[sqlx::test(migrations = "../../migrations")]
async fn list_orgs_paginates_with_cursor(pool: PgPool) {
    let user = Uuid::new_v4();
    let mut created = vec![];
    for i in 0..5 {
        let r = send(
            test_app(pool.clone()),
            Method::POST,
            "/api/v1/orgs",
            Some(user),
            Some(json!({"name": format!("Org {i}"), "slug": format!("org-{i}")})),
        )
        .await;
        assert_eq!(r.status, StatusCode::CREATED);
        created.push(r.body["id"].as_str().unwrap().to_string());
    }
    // an org of someone else must never show up
    send(test_app(pool.clone()), Method::POST, "/api/v1/orgs", Some(Uuid::new_v4()), Some(json!({"name":"Other","slug":"other-org"}))).await;

    let mut seen = vec![];
    let mut cursor: Option<String> = None;
    let mut pages = 0;
    loop {
        let uri = match &cursor {
            Some(c) => format!("/api/v1/orgs?limit=2&cursor={c}"),
            None => "/api/v1/orgs?limit=2".to_string(),
        };
        let r = send(test_app(pool.clone()), Method::GET, &uri, Some(user), None).await;
        assert_eq!(r.status, StatusCode::OK, "{}", r.body);
        let items = r.body["items"].as_array().unwrap();
        assert!(items.len() <= 2);
        for it in items {
            assert_eq!(it["role"], "owner");
            seen.push(it["id"].as_str().unwrap().to_string());
        }
        pages += 1;
        match r.body["next_cursor"].as_str() {
            Some(c) => cursor = Some(c.to_string()),
            None => {
                assert!(r.body["next_cursor"].is_null());
                break;
            }
        }
        assert!(pages < 10);
    }
    assert_eq!(pages, 3);
    assert_eq!(seen.len(), 5);
    let mut a = seen.clone();
    a.sort();
    a.dedup();
    assert_eq!(a.len(), 5, "no duplicates");
    let mut b = created.clone();
    b.sort();
    assert_eq!(a, b);
}

#[sqlx::test(migrations = "../../migrations")]
async fn list_orgs_exact_page_has_no_next_cursor(pool: PgPool) {
    let user = Uuid::new_v4();
    for i in 0..2 {
        send(test_app(pool.clone()), Method::POST, "/api/v1/orgs", Some(user), Some(json!({"name":"o","slug":format!("org-{i}")}))).await;
    }
    let r = send(test_app(pool), Method::GET, "/api/v1/orgs?limit=2", Some(user), None).await;
    assert_eq!(r.body["items"].as_array().unwrap().len(), 2);
    assert!(r.body["next_cursor"].is_null());
}

#[sqlx::test(migrations = "../../migrations")]
async fn list_orgs_bad_params_400(pool: PgPool) {
    let user = Uuid::new_v4();
    for q in ["cursor=garbage", "limit=abc", "cursor=zz"] {
        let r = send(test_app(pool.clone()), Method::GET, &format!("/api/v1/orgs?{q}"), Some(user), None).await;
        r.assert_problem(400);
    }
    // limit is clamped, not rejected
    for q in ["limit=0", "limit=100000"] {
        let r = send(test_app(pool.clone()), Method::GET, &format!("/api/v1/orgs?{q}"), Some(user), None).await;
        assert_eq!(r.status, StatusCode::OK);
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn user_in_no_org_lists_empty_not_500(pool: PgPool) {
    let r = send(test_app(pool), Method::GET, "/api/v1/orgs", Some(Uuid::new_v4()), None).await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(r.body["items"], json!([]));
    assert!(r.body["next_cursor"].is_null());
}

#[sqlx::test(migrations = "../../migrations")]
async fn delete_org_owner_only(pool: PgPool) {
    let org = new_org(&pool).await;
    let (owner, admin) = (Uuid::new_v4(), Uuid::new_v4());
    add_member(&pool, org, owner, "owner").await;
    add_member(&pool, org, admin, "admin").await;
    let uri = format!("/api/v1/orgs/{org}");
    let r = send(test_app(pool.clone()), Method::DELETE, &uri, Some(admin), None).await;
    r.assert_problem(403);
    let r = send(test_app(pool.clone()), Method::DELETE, &uri, Some(Uuid::new_v4()), None).await;
    r.assert_problem(404);
    let r = send(test_app(pool.clone()), Method::DELETE, &uri, Some(owner), None).await;
    assert_eq!(r.status, StatusCode::NO_CONTENT);
    let n: i64 = sqlx::query_scalar("SELECT count(*) FROM organizations WHERE id = $1").bind(org).fetch_one(&pool).await.unwrap();
    assert_eq!(n, 0);
    let m: i64 = sqlx::query_scalar("SELECT count(*) FROM organization_members WHERE organization_id = $1").bind(org).fetch_one(&pool).await.unwrap();
    assert_eq!(m, 0);
}

fn hex(s: &str) -> String {
    s.bytes().map(|b| format!("{b:02x}")).collect()
}

#[sqlx::test(migrations = "../../migrations")]
async fn forged_out_of_range_cursor_400(pool: PgPool) {
    let user = Uuid::new_v4();
    let id = Uuid::new_v4();
    for micros in [i64::MAX.to_string(), i64::MIN.to_string(), "-1".to_string(), "253402300800000000".to_string()] {
        let c = hex(&format!("{micros}.{id}"));
        let r = send(test_app(pool.clone()), Method::GET, &format!("/api/v1/orgs?cursor={c}"), Some(user), None).await;
        r.assert_problem(400);
    }
}
