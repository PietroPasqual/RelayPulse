use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};

use relaypulse_api::ssrf::{
    is_blocked_ip, parse_target, resolve_checked, Resolver, SsrfError, SsrfPolicy,
};

struct PanicResolver;

impl Resolver for PanicResolver {
    async fn lookup(&self, host: &str, _port: u16) -> std::io::Result<Vec<IpAddr>> {
        panic!("resolver should not have been called for host {host}");
    }
}

struct StubResolver(Result<Vec<IpAddr>, std::io::ErrorKind>);

impl Resolver for StubResolver {
    async fn lookup(&self, _host: &str, _port: u16) -> std::io::Result<Vec<IpAddr>> {
        match &self.0 {
            Ok(ips) => Ok(ips.clone()),
            Err(kind) => Err(std::io::Error::from(*kind)),
        }
    }
}

#[test]
fn blocked_ip_table() {
    let cases: &[(&str, bool)] = &[
        // 0.0.0.0/8 & unspecified
        ("0.0.0.0", true),
        ("0.255.255.255", true),
        ("1.0.0.0", false),
        // 10.0.0.0/8
        ("9.255.255.255", false),
        ("10.0.0.0", true),
        ("10.255.255.255", true),
        ("11.0.0.0", false),
        // 100.64.0.0/10
        ("100.63.255.255", false),
        ("100.64.0.0", true),
        ("100.127.255.255", true),
        ("100.128.0.0", false),
        // 127.0.0.0/8
        ("126.255.255.255", false),
        ("127.0.0.0", true),
        ("127.0.0.1", true),
        ("127.255.255.255", true),
        ("128.0.0.0", false),
        // 169.254.0.0/16
        ("169.253.255.255", false),
        ("169.254.0.0", true),
        ("169.254.169.254", true),
        ("169.254.255.255", true),
        ("169.255.0.0", false),
        // 172.16.0.0/12
        ("172.15.255.255", false),
        ("172.16.0.0", true),
        ("172.31.255.255", true),
        ("172.32.0.0", false),
        // 192.168.0.0/16
        ("192.167.255.255", false),
        ("192.168.0.0", true),
        ("192.168.255.255", true),
        ("192.169.0.1", false),
        // multicast & broadcast
        ("223.255.255.255", false),
        ("224.0.0.0", true),
        ("239.255.255.255", true),
        ("255.255.255.255", true),
        // public IPv4
        ("8.8.8.8", false),
        // IPv6 unspecified & loopback
        ("::", true),
        ("::1", true),
        // fc00::/7
        ("fbff:ffff:ffff:ffff:ffff:ffff:ffff:ffff", false),
        ("fc00::", true),
        ("fc00::1", true),
        ("fdff::1", true),
        ("fdff:ffff:ffff:ffff:ffff:ffff:ffff:ffff", true),
        ("fe00::", false),
        // fe80::/10
        ("fe7f:ffff:ffff:ffff:ffff:ffff:ffff:ffff", false),
        ("fe80::", true),
        ("fe80::1", true),
        ("febf:ffff:ffff:ffff:ffff:ffff:ffff:ffff", true),
        ("fec0::", false),
        // IPv6 multicast
        ("feff:ffff:ffff:ffff:ffff:ffff:ffff:ffff", false),
        ("ff00::", true),
        ("ff02::1", true),
        // IPv4-mapped IPv6
        ("::ffff:127.0.0.1", true),
        ("::ffff:10.0.0.1", true),
        ("::ffff:169.254.169.254", true),
        ("::ffff:8.8.8.8", false),
        // Public IPv6
        ("2606:4700::1111", false),
    ];

    for (raw, expected_blocked) in cases {
        let ip: IpAddr = raw.parse().expect("valid ip literal");
        assert_eq!(
            is_blocked_ip(ip),
            *expected_blocked,
            "unexpected is_blocked_ip result for {raw}"
        );
    }
}

#[tokio::test]
async fn literal_forms_rejected() {
    let urls = [
        "http://2130706433/",
        "http://0x7f.1/",
        "http://127.1/",
        "http://[::ffff:127.0.0.1]/",
        "http://0.0.0.0/",
    ];

    let policy = SsrfPolicy::strict();
    for raw in urls {
        let url = parse_target(raw).unwrap_or_else(|e| panic!("parse_target({raw}) failed: {e}"));
        let res = resolve_checked(&PanicResolver, &url, &policy).await;
        assert!(
            matches!(res, Err(SsrfError::BlockedAddress(_))),
            "expected BlockedAddress for {raw}, got {res:?}"
        );
    }
}

#[test]
fn scheme_and_userinfo_rejected() {
    assert_eq!(parse_target("ftp://example.com/"), Err(SsrfError::BadScheme));
    assert_eq!(parse_target("file:///etc/passwd"), Err(SsrfError::BadScheme));
    assert_eq!(
        parse_target("http://user:pw@example.com/"),
        Err(SsrfError::UserInfoNotAllowed)
    );
    assert_eq!(
        parse_target("http://user@example.com/"),
        Err(SsrfError::UserInfoNotAllowed)
    );
}

#[tokio::test]
async fn mixed_public_and_private_answers_rejected() {
    let resolver = StubResolver(Ok(vec![
        IpAddr::V4(Ipv4Addr::new(93, 184, 216, 34)),
        IpAddr::V4(Ipv4Addr::new(10, 0, 0, 1)),
    ]));
    let url = parse_target("https://example.com/health").unwrap();
    let res = resolve_checked(&resolver, &url, &SsrfPolicy::strict()).await;
    assert_eq!(
        res,
        Err(SsrfError::BlockedAddress(IpAddr::V4(Ipv4Addr::new(10, 0, 0, 1))))
    );
}

#[tokio::test]
async fn all_public_answers_ok_and_first_returned() {
    let first = IpAddr::V4(Ipv4Addr::new(93, 184, 216, 34));
    let second = IpAddr::V6(Ipv6Addr::new(0x2606, 0x2800, 0x220, 0x1, 0, 0, 0, 0x248));
    let resolver = StubResolver(Ok(vec![first, second]));
    let url = parse_target("https://example.com/health").unwrap();
    let res = resolve_checked(&resolver, &url, &SsrfPolicy::strict()).await;
    assert_eq!(res, Ok(SocketAddr::new(first, 443)));
}

#[tokio::test]
async fn permissive_policy_allows_loopback() {
    let url = parse_target("http://127.0.0.1:8080/health").unwrap();
    let res = resolve_checked(&PanicResolver, &url, &SsrfPolicy::permissive()).await;
    assert_eq!(
        res,
        Ok(SocketAddr::new(IpAddr::V4(Ipv4Addr::new(127, 0, 0, 1)), 8080))
    );
}

#[tokio::test]
async fn empty_answer_is_no_addresses() {
    let resolver = StubResolver(Ok(vec![]));
    let url = parse_target("http://empty.example.com/").unwrap();
    let res = resolve_checked(&resolver, &url, &SsrfPolicy::strict()).await;
    assert_eq!(res, Err(SsrfError::NoAddresses));
}
