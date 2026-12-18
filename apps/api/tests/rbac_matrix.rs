use relaypulse_api::rbac::{can, Action, Env, Role};

#[test]
fn public_api_smoke() {
    assert!(can(Role::Owner, Action::OrgDelete, Env::Production));
    assert!(!can(Role::Admin, Action::OrgDelete, Env::Staging));
    assert!(can(Role::Viewer, Action::DeliveryInspect, Env::Development));
    assert!(!can(Role::Developer, Action::MonitorCreate, Env::Production));
}
