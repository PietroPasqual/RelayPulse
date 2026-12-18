use axum::{http::header, response::IntoResponse};
use relaypulse_api::{error::contention, ApiError};
use sqlx::PgPool;

#[tokio::test]
async fn service_unavailable_is_503_problem_with_retry_after() {
    let res = ApiError::ServiceUnavailable.into_response();
    assert_eq!(res.status().as_u16(), 503);
    assert_eq!(res.headers()[header::CONTENT_TYPE], "application/problem+json");
    assert_eq!(res.headers()[header::RETRY_AFTER], "1");
}

#[test]
fn other_errors_have_no_retry_after() {
    assert!(ApiError::Internal.into_response().headers().get(header::RETRY_AFTER).is_none());
}

/// 55P03 produced by a real lock conflict (NOWAIT) maps to ServiceUnavailable,
/// while an unrelated database error does not.
#[sqlx::test(migrations = "../../migrations")]
async fn lock_not_available_maps_to_service_unavailable(pool: PgPool) {
    let org: uuid::Uuid =
        sqlx::query_scalar("INSERT INTO organizations (name, slug) VALUES ('x', 'x-org') RETURNING id")
            .fetch_one(&pool)
            .await
            .unwrap();
    let mut holder = pool.begin().await.unwrap();
    sqlx::query("SELECT 1 FROM organizations WHERE id = $1 FOR UPDATE")
        .bind(org)
        .execute(&mut *holder)
        .await
        .unwrap();
    let err = sqlx::query("SELECT 1 FROM organizations WHERE id = $1 FOR UPDATE NOWAIT")
        .bind(org)
        .execute(&pool)
        .await
        .unwrap_err();
    assert!(matches!(contention(&err), Some(ApiError::ServiceUnavailable)), "{err}");
    holder.rollback().await.unwrap();

    let other = sqlx::query("SELECT * FROM no_such_table").execute(&pool).await.unwrap_err();
    assert!(contention(&other).is_none());
}

/// Real deadlock (40P01) between two transactions maps to ServiceUnavailable.
#[sqlx::test(migrations = "../../migrations")]
async fn deadlock_maps_to_service_unavailable(pool: PgPool) {
    let mut ids = vec![];
    for slug in ["dl-a", "dl-b"] {
        ids.push(
            sqlx::query_scalar::<_, uuid::Uuid>("INSERT INTO organizations (name, slug) VALUES ($1, $1) RETURNING id")
                .bind(slug)
                .fetch_one(&pool)
                .await
                .unwrap(),
        );
    }
    let (a, b) = (ids[0], ids[1]);
    let lock = "SELECT 1 FROM organizations WHERE id = $1 FOR UPDATE";
    let mut t1 = pool.begin().await.unwrap();
    let mut t2 = pool.begin().await.unwrap();
    sqlx::query(lock).bind(a).execute(&mut *t1).await.unwrap();
    sqlx::query(lock).bind(b).execute(&mut *t2).await.unwrap();
    let h1 = tokio::spawn(async move {
        let r = sqlx::query(lock).bind(b).execute(&mut *t1).await;
        (r, t1)
    });
    // Wait until t1 is blocked, then close the cycle.
    for _ in 0..500 {
        let n: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM pg_stat_activity WHERE datname = current_database() AND wait_event_type = 'Lock'",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        if n > 0 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    let r2 = sqlx::query(lock).bind(a).execute(&mut *t2).await;
    let (r1, _t1) = h1.await.unwrap();
    let errs: Vec<_> = [r1, r2].into_iter().filter_map(Result::err).collect();
    assert_eq!(errs.len(), 1, "exactly one side is the deadlock victim");
    assert!(matches!(contention(&errs[0]), Some(ApiError::ServiceUnavailable)), "{}", errs[0]);
}
