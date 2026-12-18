use std::collections::BTreeMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::body::Body;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use axum::routing::{get, post};
use axum::Router;
use tokio::net::TcpListener;
use url::Url;

use relaypulse_api::checker::{run_check, CheckTarget, MAX_BODY_BYTES};
use relaypulse_api::monitor_state::Outcome;
use relaypulse_api::ssrf::{Resolver, SsrfPolicy, SystemResolver};

async fn spawn_server(app: Router) -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    addr
}

fn default_target(url: &str) -> CheckTarget {
    CheckTarget {
        url: Url::parse(url).unwrap(),
        method: reqwest::Method::GET,
        headers: BTreeMap::new(),
        body: None,
        timeout: Duration::from_secs(5),
        expected_status: (200, 299),
        expect_body_contains: None,
        expect_json_pointer: None,
        expect_json_value: None,
        degraded_ms: 1500,
    }
}

struct CountingResolver {
    ip: IpAddr,
    calls: AtomicUsize,
}

impl Resolver for CountingResolver {
    async fn lookup(&self, _host: &str, _port: u16) -> std::io::Result<Vec<IpAddr>> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        Ok(vec![self.ip])
    }
}

struct FailingResolver;

impl Resolver for FailingResolver {
    async fn lookup(&self, _host: &str, _port: u16) -> std::io::Result<Vec<IpAddr>> {
        Err(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            "nxdomain",
        ))
    }
}

#[tokio::test]
async fn up_on_200() {
    let addr = spawn_server(Router::new().route("/", get(|| async { "ok" }))).await;
    let target = default_target(&format!("http://{addr}/"));

    let res = run_check(&target, &SystemResolver, &SsrfPolicy::permissive()).await;

    assert_eq!(res.outcome, Outcome::Up);
    assert_eq!(res.http_status, Some(200));
    assert!(res.latency_ms.is_some());
    assert!(res.ttfb_ms.is_some());
    assert_eq!(res.error_code, None);
    assert_eq!(res.error_message, None);
}

#[tokio::test]
async fn degraded_when_slower_than_threshold() {
    let addr = spawn_server(Router::new().route(
        "/",
        get(|| async {
            tokio::time::sleep(Duration::from_millis(80)).await;
            "slow"
        }),
    ))
    .await;

    let mut target = default_target(&format!("http://{addr}/"));
    target.degraded_ms = 20;

    let res = run_check(&target, &SystemResolver, &SsrfPolicy::permissive()).await;

    assert_eq!(res.outcome, Outcome::Degraded);
    assert_eq!(res.http_status, Some(200));
    assert!(res.latency_ms.unwrap() > 20);
    assert_eq!(res.error_code, None);
}

#[tokio::test]
async fn fail_on_503_has_http_status_code() {
    let addr = spawn_server(Router::new().route(
        "/",
        get(|| async { (StatusCode::SERVICE_UNAVAILABLE, "unavailable") }),
    ))
    .await;

    let target = default_target(&format!("http://{addr}/"));
    let res = run_check(&target, &SystemResolver, &SsrfPolicy::permissive()).await;

    assert_eq!(res.outcome, Outcome::Fail);
    assert_eq!(res.http_status, Some(503));
    assert_eq!(res.error_code, Some("http_status"));
}

#[tokio::test]
async fn status_range_customisable() {
    let addr = spawn_server(Router::new().route(
        "/",
        get(|| async { (StatusCode::CREATED, "created") }),
    ))
    .await;

    let mut target = default_target(&format!("http://{addr}/"));
    target.expected_status = (201, 201);
    let res = run_check(&target, &SystemResolver, &SsrfPolicy::permissive()).await;
    assert_eq!(res.outcome, Outcome::Up);
    assert_eq!(res.http_status, Some(201));

    let mut target_reject = default_target(&format!("http://{addr}/"));
    target_reject.expected_status = (200, 200);
    let res2 = run_check(&target_reject, &SystemResolver, &SsrfPolicy::permissive()).await;
    assert_eq!(res2.outcome, Outcome::Fail);
    assert_eq!(res2.http_status, Some(201));
    assert_eq!(res2.error_code, Some("http_status"));
}

#[tokio::test]
async fn redirect_not_followed_and_target_never_hit() {
    let target_hits = Arc::new(AtomicUsize::new(0));
    let target_hits_clone = Arc::clone(&target_hits);

    let second_addr = spawn_server(Router::new().route(
        "/secret",
        get(move || {
            let hits = Arc::clone(&target_hits_clone);
            async move {
                hits.fetch_add(1, Ordering::SeqCst);
                "should not be reached"
            }
        }),
    ))
    .await;

    let redirect_location = format!("http://{second_addr}/secret");
    let first_addr = spawn_server(Router::new().route(
        "/",
        get(move || {
            let loc = redirect_location.clone();
            async move {
                Response::builder()
                    .status(StatusCode::FOUND)
                    .header("location", loc)
                    .body(Body::empty())
                    .unwrap()
            }
        }),
    ))
    .await;

    let target = default_target(&format!("http://{first_addr}/"));
    let res = run_check(&target, &SystemResolver, &SsrfPolicy::permissive()).await;

    assert_eq!(res.outcome, Outcome::Fail);
    assert_eq!(res.http_status, Some(302));
    assert_eq!(res.error_code, Some("http_status"));
    assert_eq!(target_hits.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn timeout_fails_within_budget() {
    let addr = spawn_server(Router::new().route(
        "/",
        get(|| async {
            tokio::time::sleep(Duration::from_secs(5)).await;
            "late"
        }),
    ))
    .await;

    let mut target = default_target(&format!("http://{addr}/"));
    target.timeout = Duration::from_secs(1);

    let start = Instant::now();
    let res = run_check(&target, &SystemResolver, &SsrfPolicy::permissive()).await;
    let elapsed = start.elapsed();

    assert_eq!(res.outcome, Outcome::Fail);
    assert_eq!(res.error_code, Some("timeout"));
    assert!(
        elapsed < Duration::from_secs(2),
        "expected timeout in < 2s, took {elapsed:?}"
    );
}

#[tokio::test]
async fn endless_body_is_bounded() {
    let bytes_sent = Arc::new(AtomicUsize::new(0));
    let bytes_sent_clone = Arc::clone(&bytes_sent);

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();

    tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let mut req_buf = [0u8; 4096];
        loop {
            stream.readable().await.unwrap();
            match stream.try_read(&mut req_buf) {
                Ok(0) => return,
                Ok(_) => break,
                Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => continue,
                Err(_) => return,
            }
        }

        let header = b"HTTP/1.1 200 OK\r\nContent-Length: 52428800\r\nConnection: close\r\n\r\n";
        let mut offset = 0;
        while offset < header.len() {
            stream.writable().await.unwrap();
            match stream.try_write(&header[offset..]) {
                Ok(n) => offset += n,
                Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => continue,
                Err(_) => return,
            }
        }

        let chunk = vec![b'a'; 8192];
        let mut total = 0usize;
        while total < 50 * 1024 * 1024 {
            if stream.writable().await.is_err() {
                break;
            }
            match stream.try_write(&chunk) {
                Ok(n) => {
                    total += n;
                    bytes_sent_clone.fetch_add(n, Ordering::SeqCst);
                    tokio::task::yield_now().await;
                }
                Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => continue,
                Err(_) => break,
            }
        }
    });

    let mut target = default_target(&format!("http://{addr}/"));
    target.timeout = Duration::from_secs(3);

    let res = run_check(&target, &SystemResolver, &SsrfPolicy::permissive()).await;

    assert_eq!(res.outcome, Outcome::Up);
    assert_eq!(res.http_status, Some(200));
    let total_sent = bytes_sent.load(Ordering::SeqCst);
    assert!(
        total_sent <= MAX_BODY_BYTES + 256 * 1024,
        "server sent too many bytes: {total_sent}"
    );
}

#[tokio::test]
async fn substring_assertion_on_prefix_passes() {
    let addr = spawn_server(Router::new().route("/", get(|| async { "hello relaypulse world" }))).await;

    let mut target = default_target(&format!("http://{addr}/"));
    target.expect_body_contains = Some("relaypulse".to_string());

    let res = run_check(&target, &SystemResolver, &SsrfPolicy::permissive()).await;
    assert_eq!(res.outcome, Outcome::Up);
    assert_eq!(res.error_code, None);
}

#[tokio::test]
async fn substring_beyond_64kb_fails() {
    let addr = spawn_server(Router::new().route(
        "/",
        get(|| async {
            let mut body = "x".repeat(MAX_BODY_BYTES + 100);
            body.push_str("NEEDLE");
            body
        }),
    ))
    .await;

    let mut target = default_target(&format!("http://{addr}/"));
    target.expect_body_contains = Some("NEEDLE".to_string());

    let res = run_check(&target, &SystemResolver, &SsrfPolicy::permissive()).await;
    assert_eq!(res.outcome, Outcome::Fail);
    assert_eq!(res.http_status, Some(200));
    assert_eq!(res.error_code, Some("assertion_failed"));
}

#[tokio::test]
async fn json_pointer_assertion() {
    let json_addr = spawn_server(Router::new().route(
        "/",
        get(|| async { r#"{"status":"ok","nested":{"count":42}}"# }),
    ))
    .await;
    let text_addr = spawn_server(Router::new().route("/", get(|| async { "not json at all" }))).await;

    // Match string
    let mut t_match = default_target(&format!("http://{json_addr}/"));
    t_match.expect_json_pointer = Some("/status".to_string());
    t_match.expect_json_value = Some("ok".to_string());
    let res = run_check(&t_match, &SystemResolver, &SsrfPolicy::permissive()).await;
    assert_eq!(res.outcome, Outcome::Up);

    // Match number without expect_json_value (existence only)
    let mut t_exists = default_target(&format!("http://{json_addr}/"));
    t_exists.expect_json_pointer = Some("/nested/count".to_string());
    let res = run_check(&t_exists, &SystemResolver, &SsrfPolicy::permissive()).await;
    assert_eq!(res.outcome, Outcome::Up);

    // Mismatch value
    let mut t_mismatch = default_target(&format!("http://{json_addr}/"));
    t_mismatch.expect_json_pointer = Some("/status".to_string());
    t_mismatch.expect_json_value = Some("degraded".to_string());
    let res = run_check(&t_mismatch, &SystemResolver, &SsrfPolicy::permissive()).await;
    assert_eq!(res.outcome, Outcome::Fail);
    assert_eq!(res.error_code, Some("assertion_failed"));

    // Missing pointer
    let mut t_missing = default_target(&format!("http://{json_addr}/"));
    t_missing.expect_json_pointer = Some("/missing".to_string());
    let res = run_check(&t_missing, &SystemResolver, &SsrfPolicy::permissive()).await;
    assert_eq!(res.outcome, Outcome::Fail);
    assert_eq!(res.error_code, Some("assertion_failed"));

    // Non-JSON body
    let mut t_non_json = default_target(&format!("http://{text_addr}/"));
    t_non_json.expect_json_pointer = Some("/status".to_string());
    let res = run_check(&t_non_json, &SystemResolver, &SsrfPolicy::permissive()).await;
    assert_eq!(res.outcome, Outcome::Fail);
    assert_eq!(res.error_code, Some("assertion_failed"));
}

#[tokio::test]
async fn strict_policy_blocks_loopback_without_request() {
    let hits = Arc::new(AtomicUsize::new(0));
    let hits_clone = Arc::clone(&hits);

    let addr = spawn_server(Router::new().route(
        "/",
        get(move || {
            let h = Arc::clone(&hits_clone);
            async move {
                h.fetch_add(1, Ordering::SeqCst);
                "ok"
            }
        }),
    ))
    .await;

    let target = default_target(&format!("http://{addr}/"));
    let res = run_check(&target, &SystemResolver, &SsrfPolicy::strict()).await;

    assert_eq!(res.outcome, Outcome::BlockedSsrf);
    assert_eq!(res.error_code, Some("ssrf_blocked"));
    assert_eq!(res.http_status, None);
    assert_eq!(hits.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn dns_pinned_single_lookup() {
    let addr = spawn_server(Router::new().route("/", get(|| async { "pinned" }))).await;

    let resolver = CountingResolver {
        ip: IpAddr::V4(Ipv4Addr::LOCALHOST),
        calls: AtomicUsize::new(0),
    };

    let target = default_target(&format!("http://pinned.example.test:{}/", addr.port()));
    let res = run_check(&target, &resolver, &SsrfPolicy::permissive()).await;

    assert_eq!(res.outcome, Outcome::Up);
    assert_eq!(res.http_status, Some(200));
    assert!(res.dns_ms.is_some());
    assert_eq!(resolver.calls.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn dns_error_maps_to_dns_error() {
    let target = default_target("http://nonexistent.example.test/");
    let res = run_check(&target, &FailingResolver, &SsrfPolicy::strict()).await;

    assert_eq!(res.outcome, Outcome::Fail);
    assert_eq!(res.error_code, Some("dns_error"));
    assert_eq!(res.http_status, None);
}

#[tokio::test]
async fn custom_headers_and_post_body_are_sent() {
    #[derive(Clone)]
    struct Capture {
        header: Arc<tokio::sync::Mutex<Option<String>>>,
        body: Arc<tokio::sync::Mutex<Option<String>>>,
    }

    let capture = Capture {
        header: Arc::new(tokio::sync::Mutex::new(None)),
        body: Arc::new(tokio::sync::Mutex::new(None)),
    };

    let addr = spawn_server(
        Router::new()
            .route(
                "/hook",
                post(
                    |State(cap): State<Capture>, headers: HeaderMap, body: String| async move {
                        let val = headers
                            .get("x-custom-token")
                            .and_then(|v| v.to_str().ok())
                            .map(str::to_owned);
                        *cap.header.lock().await = val;
                        *cap.body.lock().await = Some(body);
                        "accepted"
                    },
                ),
            )
            .with_state(capture.clone()),
    )
    .await;

    let mut target = default_target(&format!("http://{addr}/hook"));
    target.method = reqwest::Method::POST;
    target
        .headers
        .insert("x-custom-token".to_string(), "secret-123".to_string());
    target.body = Some(r#"{"ping":true}"#.to_string());

    let res = run_check(&target, &SystemResolver, &SsrfPolicy::permissive()).await;

    assert_eq!(res.outcome, Outcome::Up);
    assert_eq!(
        capture.header.lock().await.as_deref(),
        Some("secret-123")
    );
    assert_eq!(
        capture.body.lock().await.as_deref(),
        Some(r#"{"ping":true}"#)
    );
}
