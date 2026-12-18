pub mod audit;
pub mod deliveries;
pub mod demo;
pub mod incidents;
pub mod members;
pub mod monitors;
pub mod orgs;
pub mod public_status;
pub mod webhooks;

use axum::Router;

use crate::AppState;

pub fn router() -> Router<AppState> {
    Router::new()
        .merge(audit::router())
        .merge(orgs::router())
        .merge(members::router())
        .merge(monitors::router())
        .merge(incidents::router())
        .merge(public_status::router())
        .merge(webhooks::router())
        .merge(deliveries::router())
        .merge(demo::router())
}
