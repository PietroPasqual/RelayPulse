use std::future::Future;
use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};

use thiserror::Error;
use url::{Host, ParseError, Url};

const MAX_URL_LEN: usize = 2048;

#[derive(Debug, Clone, Copy)]
pub struct SsrfPolicy {
    pub allow_private: bool,
}

impl SsrfPolicy {
    pub fn strict() -> Self {
        Self {
            allow_private: false,
        }
    }

    pub fn permissive() -> Self {
        Self {
            allow_private: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum SsrfError {
    #[error("unsupported URL scheme")]
    BadScheme,
    #[error("URL is missing a host")]
    MissingHost,
    #[error("URL userinfo is not allowed")]
    UserInfoNotAllowed,
    #[error("URL exceeds maximum length")]
    UrlTooLong,
    #[error("target address is blocked")]
    BlockedAddress(IpAddr),
    #[error("no addresses resolved for host")]
    NoAddresses,
    #[error("DNS resolution failed")]
    Resolve(String),
}

pub fn is_blocked_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => is_blocked_v4(v4),
        IpAddr::V6(v6) => is_blocked_v6(v6),
    }
}

fn is_blocked_v4(ip: Ipv4Addr) -> bool {
    let [a, b, ..] = ip.octets();
    let is_this_network = a == 0;
    let is_cgnat = a == 100 && (64..=127).contains(&b);

    ip.is_unspecified()
        || is_this_network
        || ip.is_loopback()
        || ip.is_private()
        || ip.is_link_local()
        || is_cgnat
        || ip.is_broadcast()
        || ip.is_multicast()
}

fn is_blocked_v6(ip: Ipv6Addr) -> bool {
    if let Some(v4) = ip.to_ipv4_mapped() {
        return is_blocked_v4(v4);
    }

    if ip.is_unspecified() || ip.is_loopback() || ip.is_multicast() {
        return true;
    }

    if let Some(v4) = ip.to_ipv4() {
        return is_blocked_v4(v4);
    }

    let seg0 = ip.segments()[0];
    let is_unique_local = (seg0 & 0xfe00) == 0xfc00; // fc00::/7
    let is_link_local = (seg0 & 0xffc0) == 0xfe80; // fe80::/10

    is_unique_local || is_link_local
}

pub fn parse_target(raw: &str) -> Result<Url, SsrfError> {
    if raw.len() > MAX_URL_LEN {
        return Err(SsrfError::UrlTooLong);
    }

    let url = Url::parse(raw).map_err(|err| match err {
        ParseError::EmptyHost => SsrfError::MissingHost,
        _ => SsrfError::BadScheme,
    })?;

    match url.scheme() {
        "http" | "https" => {}
        _ => return Err(SsrfError::BadScheme),
    }

    if !url.username().is_empty() || url.password().is_some() {
        return Err(SsrfError::UserInfoNotAllowed);
    }

    if url.host().is_none() || matches!(url.host_str(), Some("")) {
        return Err(SsrfError::MissingHost);
    }

    Ok(url)
}

pub trait Resolver {
    fn lookup(
        &self,
        host: &str,
        port: u16,
    ) -> impl Future<Output = io::Result<Vec<IpAddr>>> + Send;
}

#[derive(Debug, Clone, Copy, Default)]
pub struct SystemResolver;

impl Resolver for SystemResolver {
    async fn lookup(&self, host: &str, port: u16) -> io::Result<Vec<IpAddr>> {
        let addrs = tokio::net::lookup_host((host, port)).await?;
        Ok(addrs.map(|sa| sa.ip()).collect())
    }
}

pub async fn resolve_checked<R: Resolver>(
    r: &R,
    url: &Url,
    policy: &SsrfPolicy,
) -> Result<SocketAddr, SsrfError> {
    let port = url.port_or_known_default().unwrap_or(80);

    match url.host() {
        None => Err(SsrfError::MissingHost),
        Some(Host::Ipv4(v4)) => {
            let ip = IpAddr::V4(v4);
            if !policy.allow_private && is_blocked_ip(ip) {
                return Err(SsrfError::BlockedAddress(ip));
            }
            Ok(SocketAddr::new(ip, port))
        }
        Some(Host::Ipv6(v6)) => {
            let ip = IpAddr::V6(v6);
            if !policy.allow_private && is_blocked_ip(ip) {
                return Err(SsrfError::BlockedAddress(ip));
            }
            Ok(SocketAddr::new(ip, port))
        }
        Some(Host::Domain(host)) => {
            let addrs = r
                .lookup(host, port)
                .await
                .map_err(|e| SsrfError::Resolve(e.to_string()))?;

            if addrs.is_empty() {
                return Err(SsrfError::NoAddresses);
            }

            if !policy.allow_private {
                for &ip in &addrs {
                    if is_blocked_ip(ip) {
                        return Err(SsrfError::BlockedAddress(ip));
                    }
                }
            }

            Ok(SocketAddr::new(addrs[0], port))
        }
    }
}
