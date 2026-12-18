//! Pure RBAC matrix (spec section 2.3). No I/O.

use std::fmt;
use std::str::FromStr;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Role {
    Viewer,
    Developer,
    Admin,
    Owner,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Env {
    Production,
    Staging,
    Development,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Action {
    OrgDelete,
    MemberManage,
    MonitorCreate,
    MonitorEdit,
    MonitorDelete,
    IncidentAck,
    WebhookWrite,
    WebhookSecret,
    DeliveryInspect,
    DeliveryReplay,
    ApiKeyManageAll,
    ApiKeyManageOwn,
    AuditRead,
    StatusPageConfig,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParseError(pub String);

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "unknown value: {}", self.0)
    }
}

impl std::error::Error for ParseError {}

impl fmt::Display for Role {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Role::Owner => "owner",
            Role::Admin => "admin",
            Role::Developer => "developer",
            Role::Viewer => "viewer",
        })
    }
}

impl FromStr for Role {
    type Err = ParseError;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "owner" => Ok(Role::Owner),
            "admin" => Ok(Role::Admin),
            "developer" => Ok(Role::Developer),
            "viewer" => Ok(Role::Viewer),
            other => Err(ParseError(other.to_string())),
        }
    }
}

impl fmt::Display for Env {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Env::Production => "production",
            Env::Staging => "staging",
            Env::Development => "development",
        })
    }
}

impl FromStr for Env {
    type Err = ParseError;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "production" => Ok(Env::Production),
            "staging" => Ok(Env::Staging),
            "development" => Ok(Env::Development),
            other => Err(ParseError(other.to_string())),
        }
    }
}

/// Exhaustive on `Action` (no wildcard arm): adding an action fails compilation
/// until its rule is defined here.
pub fn can(role: Role, action: Action, env: Env) -> bool {
    use Role::*;
    let prod = env == Env::Production;
    match action {
        Action::OrgDelete => role == Owner,
        Action::MemberManage => role >= Admin,
        Action::MonitorCreate => {
            if prod {
                role >= Admin
            } else {
                role >= Developer
            }
        }
        Action::MonitorEdit => role >= Developer,
        Action::MonitorDelete => role >= Admin,
        Action::IncidentAck => role >= Developer,
        Action::WebhookWrite => role >= Developer,
        Action::WebhookSecret => role >= Admin,
        Action::DeliveryInspect => true,
        Action::DeliveryReplay => role >= Developer,
        Action::ApiKeyManageAll => role >= Admin,
        Action::ApiKeyManageOwn => role >= Developer,
        Action::AuditRead => role >= Admin,
        Action::StatusPageConfig => role >= Admin,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Action::*;
    use Env::*;
    use Role::*;

    const ALL_ROLES: [Role; 4] = [Owner, Admin, Developer, Viewer];
    const ALL_ENVS: [Env; 3] = [Production, Staging, Development];
    const ALL_ACTIONS: [Action; 14] = [
        OrgDelete, MemberManage, MonitorCreate, MonitorEdit, MonitorDelete, IncidentAck,
        WebhookWrite, WebhookSecret, DeliveryInspect, DeliveryReplay, ApiKeyManageAll,
        ApiKeyManageOwn, AuditRead, StatusPageConfig,
    ];

    /// (action, roles allowed in staging/development, roles allowed in production)
    fn table() -> Vec<(Action, Vec<Role>, Vec<Role>)> {
        let oa = vec![Owner, Admin];
        let oad = vec![Owner, Admin, Developer];
        let all = vec![Owner, Admin, Developer, Viewer];
        vec![
            (OrgDelete, vec![Owner], vec![Owner]),
            (MemberManage, oa.clone(), oa.clone()),
            (MonitorCreate, oad.clone(), oa.clone()),
            (MonitorEdit, oad.clone(), oad.clone()),
            (MonitorDelete, oa.clone(), oa.clone()),
            (IncidentAck, oad.clone(), oad.clone()),
            (WebhookWrite, oad.clone(), oad.clone()),
            (WebhookSecret, oa.clone(), oa.clone()),
            (DeliveryInspect, all.clone(), all.clone()),
            (DeliveryReplay, oad.clone(), oad.clone()),
            (ApiKeyManageAll, oa.clone(), oa.clone()),
            (ApiKeyManageOwn, oad.clone(), oad.clone()),
            (AuditRead, oa.clone(), oa.clone()),
            (StatusPageConfig, oa.clone(), oa.clone()),
        ]
    }

    #[test]
    fn matrix_matches_spec_2_3() {
        let t = table();
        assert_eq!(t.len(), ALL_ACTIONS.len());
        for (action, nonprod, prod) in t {
            for role in ALL_ROLES {
                for env in ALL_ENVS {
                    let allowed = if env == Production { &prod } else { &nonprod };
                    assert_eq!(
                        can(role, action, env),
                        allowed.contains(&role),
                        "{role} {action:?} {env}"
                    );
                }
            }
        }
        assert!(!can(Developer, MonitorDelete, Production));
        assert!(can(Developer, MonitorEdit, Production));
        assert!(!can(Developer, MonitorCreate, Production));
        assert!(!can(Admin, OrgDelete, Staging));
    }

    #[test]
    fn viewer_cannot_do_anything_mutating() {
        for action in ALL_ACTIONS {
            for env in ALL_ENVS {
                assert_eq!(can(Viewer, action, env), action == DeliveryInspect, "{action:?} {env}");
            }
        }
    }

    #[test]
    fn role_ordering_and_parsing() {
        assert!(Viewer < Developer && Developer < Admin && Admin < Owner);
        for r in ALL_ROLES {
            assert_eq!(r.to_string().parse::<Role>().unwrap(), r);
        }
        for e in ALL_ENVS {
            assert_eq!(e.to_string().parse::<Env>().unwrap(), e);
        }
        assert!("Owner".parse::<Role>().is_err());
        assert!("root".parse::<Role>().is_err());
        assert!("prod".parse::<Env>().is_err());
    }
}
