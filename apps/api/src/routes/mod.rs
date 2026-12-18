pub mod members;
pub mod orgs;

use axum::Router;

use crate::AppState;

pub fn router() -> Router<AppState> {
    Router::new().merge(orgs::router()).merge(members::router())
}
