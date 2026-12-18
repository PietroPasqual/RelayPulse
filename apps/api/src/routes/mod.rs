pub mod incidents;
pub mod members;
pub mod monitors;
pub mod orgs;

use axum::Router;

use crate::AppState;

pub fn router() -> Router<AppState> {
    Router::new()
        .merge(orgs::router())
        .merge(members::router())
        .merge(monitors::router())
        .merge(incidents::router())
}
