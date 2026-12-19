use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use url::{Host, Url};

use crate::monitor_state::Outcome;
use crate::ssrf::{resolve_checked, Resolver, SsrfError, SsrfPolicy};

pub const MAX_BODY_BYTES: usize = 65_536;

#[derive(Debug, Clone)]
pub struct CheckTarget {
    pub url: Url,
    pub method: reqwest::Method,
    pub headers: BTreeMap<String, String>,
    pub body: Option<String>,
    pub timeout: Duration,
    pub expected_status: (u16, u16),
    pub expect_body_contains: Option<String>,
    pub expect_json_pointer: Option<String>,
    pub expect_json_value: Option<String>,
    pub degraded_ms: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckResult {
    pub outcome: Outcome,
    pub http_status: Option<u16>,
    pub latency_ms: Option<u32>,
    pub dns_ms: Option<u32>,
    pub tls_ms: Option<u32>,
    pub ttfb_ms: Option<u32>,
    pub cert_days_remaining: Option<i64>,
    pub error_code: Option<&'static str>,
    pub error_message: Option<String>,
}

fn ms_u32(d: Duration) -> u32 {
    u32::try_from(d.as_millis()).unwrap_or(u32::MAX)
}

fn classify_reqwest_error(err: &reqwest::Error) -> &'static str {
    if err.is_timeout() {
        return "timeout";
    }
    let msg = err.to_string().to_lowercase();
    if msg.contains("tls") || msg.contains("certificate") || msg.contains("handshake") {
        return "tls_error";
    }
    if err.is_connect() {
        return "connect_error";
    }
    if err.is_builder() || err.is_request() {
        return "config_error";
    }
    if err.is_body() || err.is_decode() {
        return "body_error";
    }
    "connect_error"
}

pub async fn run_check<R: Resolver>(
    t: &CheckTarget,
    r: &R,
    policy: &SsrfPolicy,
) -> CheckResult {
    let total_start = Instant::now();
    let is_domain = matches!(t.url.host(), Some(Host::Domain(_)));

    let dns_start = Instant::now();
    let addr = match resolve_checked(r, &t.url, policy).await {
        Ok(addr) => addr,
        Err(SsrfError::BlockedAddress(_)) => {
            return CheckResult {
                outcome: Outcome::BlockedSsrf,
                http_status: None,
                latency_ms: None,
                dns_ms: is_domain.then(|| ms_u32(dns_start.elapsed())),
                tls_ms: None,
                ttfb_ms: None,
                cert_days_remaining: None,
                error_code: Some("ssrf_blocked"),
                error_message: Some("target address is blocked by SSRF policy".to_string()),
            };
        }
        Err(e @ (SsrfError::Resolve(_) | SsrfError::NoAddresses)) => {
            return CheckResult {
                outcome: Outcome::Fail,
                http_status: None,
                latency_ms: Some(ms_u32(total_start.elapsed())),
                dns_ms: is_domain.then(|| ms_u32(dns_start.elapsed())),
                tls_ms: None,
                ttfb_ms: None,
                cert_days_remaining: None,
                error_code: Some("dns_error"),
                error_message: Some(e.to_string()),
            };
        }
        Err(e) => {
            return CheckResult {
                outcome: Outcome::Fail,
                http_status: None,
                latency_ms: Some(ms_u32(total_start.elapsed())),
                dns_ms: None,
                tls_ms: None,
                ttfb_ms: None,
                cert_days_remaining: None,
                error_code: Some("config_error"),
                error_message: Some(e.to_string()),
            };
        }
    };
    let dns_ms = is_domain.then(|| ms_u32(dns_start.elapsed()));

    let (tls_ms, cert_days_remaining) = if t.url.scheme() == "https" {
        if let Some(host) = t.url.host_str() {
            match crate::tls_check::inspect_tls_cert(addr, host, t.timeout).await {
                Ok(info) => (Some(info.tls_ms), Some(info.days_remaining)),
                Err(crate::tls_check::TlsCheckError::Timeout) => {
                    return CheckResult {
                        outcome: Outcome::Fail,
                        http_status: None,
                        latency_ms: Some(
                            dns_ms
                                .unwrap_or(0)
                                .saturating_add(ms_u32(t.timeout)),
                        ),
                        dns_ms,
                        tls_ms: None,
                        ttfb_ms: None,
                        cert_days_remaining: None,
                        error_code: Some("timeout"),
                        error_message: Some("TLS handshake timed out".to_string()),
                    };
                }
                Err(_) => (None, None),
            }
        } else {
            (None, None)
        }
    } else {
        (None, None)
    };

    let mut header_map = HeaderMap::new();
    for (k, v) in &t.headers {
        let name = match HeaderName::from_bytes(k.as_bytes()) {
            Ok(n) => n,
            Err(e) => {
                return CheckResult {
                    outcome: Outcome::Fail,
                    http_status: None,
                    latency_ms: Some(ms_u32(total_start.elapsed())),
                    dns_ms,
                    tls_ms,
                    ttfb_ms: None,
                    cert_days_remaining,
                    error_code: Some("config_error"),
                    error_message: Some(format!("invalid header name: {e}")),
                };
            }
        };
        let value = match HeaderValue::from_str(v) {
            Ok(val) => val,
            Err(e) => {
                return CheckResult {
                    outcome: Outcome::Fail,
                    http_status: None,
                    latency_ms: Some(ms_u32(total_start.elapsed())),
                    dns_ms,
                    tls_ms,
                    ttfb_ms: None,
                    cert_days_remaining,
                    error_code: Some("config_error"),
                    error_message: Some(format!("invalid header value: {e}")),
                };
            }
        };
        header_map.insert(name, value);
    }

    let mut client_builder = reqwest::Client::builder()
        .use_preconfigured_tls((*crate::tls_check::shared_tls_config()).clone())
        .redirect(reqwest::redirect::Policy::none())
        .timeout(t.timeout);

    if let Some(Host::Domain(domain)) = t.url.host() {
        client_builder = client_builder.resolve(domain, addr);
    }

    let client = match client_builder.build() {
        Ok(c) => c,
        Err(e) => {
            return CheckResult {
                outcome: Outcome::Fail,
                http_status: None,
                latency_ms: Some(ms_u32(total_start.elapsed())),
                dns_ms,
                tls_ms,
                ttfb_ms: None,
                cert_days_remaining,
                error_code: Some("config_error"),
                error_message: Some(format!("failed to build HTTP client: {e}")),
            };
        }
    };

    let mut req = client.request(t.method.clone(), t.url.clone()).headers(header_map);
    if let Some(body) = &t.body {
        req = req.body(body.clone());
    }

    let http_start = Instant::now();
    let measure_latency = |dns_ms: Option<u32>, start: Instant| -> u32 {
        dns_ms.unwrap_or(0).saturating_add(ms_u32(start.elapsed()))
    };

    let io_future = async {
        let req_start = Instant::now();
        let mut resp = req.send().await.map_err(|e| {
            (
                classify_reqwest_error(&e),
                e.to_string(),
                None::<u16>,
                None::<u32>,
            )
        })?;
        let ttfb_ms = ms_u32(req_start.elapsed());
        let status = resp.status().as_u16();

        let mut buf = Vec::new();
        while buf.len() < MAX_BODY_BYTES {
            match resp.chunk().await {
                Ok(Some(chunk)) => {
                    let remaining = MAX_BODY_BYTES - buf.len();
                    if chunk.len() >= remaining {
                        buf.extend_from_slice(&chunk[..remaining]);
                        break;
                    }
                    buf.extend_from_slice(&chunk);
                }
                Ok(None) => break,
                Err(e) => {
                    let code = if e.is_timeout() {
                        "timeout"
                    } else {
                        "body_error"
                    };
                    return Err((code, e.to_string(), Some(status), Some(ttfb_ms)));
                }
            }
        }

        Ok((status, ttfb_ms, buf))
    };

    let (status, ttfb_ms, buf) = match tokio::time::timeout(t.timeout, io_future).await {
        Ok(Ok(ok)) => ok,
        Ok(Err((code, msg, status, ttfb_ms))) => {
            return CheckResult {
                outcome: Outcome::Fail,
                http_status: status,
                latency_ms: Some(measure_latency(dns_ms, http_start)),
                dns_ms,
                tls_ms,
                ttfb_ms,
                cert_days_remaining,
                error_code: Some(code),
                error_message: Some(msg),
            };
        }
        Err(_) => {
            return CheckResult {
                outcome: Outcome::Fail,
                http_status: None,
                latency_ms: Some(measure_latency(dns_ms, http_start)),
                dns_ms,
                tls_ms,
                ttfb_ms: None,
                cert_days_remaining,
                error_code: Some("timeout"),
                error_message: Some("request timed out".to_string()),
            };
        }
    };

    if status < t.expected_status.0 || status > t.expected_status.1 {
        return CheckResult {
            outcome: Outcome::Fail,
            http_status: Some(status),
            latency_ms: Some(measure_latency(dns_ms, http_start)),
            dns_ms,
            tls_ms,
            ttfb_ms: Some(ttfb_ms),
            cert_days_remaining,
            error_code: Some("http_status"),
            error_message: Some(format!("unexpected HTTP status {status}")),
        };
    }

    if let Some(needle) = &t.expect_body_contains {
        let text = String::from_utf8_lossy(&buf);
        if !text.contains(needle.as_str()) {
            return CheckResult {
                outcome: Outcome::Fail,
                http_status: Some(status),
                latency_ms: Some(measure_latency(dns_ms, http_start)),
                dns_ms,
                tls_ms,
                ttfb_ms: Some(ttfb_ms),
                cert_days_remaining,
                error_code: Some("assertion_failed"),
                error_message: Some("response body does not contain expected substring".to_string()),
            };
        }
    }

    if let Some(ptr) = &t.expect_json_pointer {
        if !ptr.is_empty() {
            let val: serde_json::Value = match serde_json::from_slice(&buf) {
                Ok(v) => v,
                Err(e) => {
                    return CheckResult {
                        outcome: Outcome::Fail,
                        http_status: Some(status),
                        latency_ms: Some(measure_latency(dns_ms, http_start)),
                        dns_ms,
                        tls_ms,
                        ttfb_ms: Some(ttfb_ms),
                        cert_days_remaining,
                        error_code: Some("assertion_failed"),
                        error_message: Some(format!("response body is not valid JSON: {e}")),
                    };
                }
            };

            let Some(found) = val.pointer(ptr) else {
                return CheckResult {
                    outcome: Outcome::Fail,
                    http_status: Some(status),
                    latency_ms: Some(measure_latency(dns_ms, http_start)),
                    dns_ms,
                    tls_ms,
                    ttfb_ms: Some(ttfb_ms),
                    cert_days_remaining,
                    error_code: Some("assertion_failed"),
                    error_message: Some(format!("JSON pointer '{ptr}' not found")),
                };
            };

            if let Some(expected) = &t.expect_json_value {
                let matches = match found {
                    serde_json::Value::String(s) => s == expected,
                    other => {
                        serde_json::from_str::<serde_json::Value>(expected).ok().as_ref()
                            == Some(other)
                    }
                };
                if !matches {
                    return CheckResult {
                        outcome: Outcome::Fail,
                        http_status: Some(status),
                        latency_ms: Some(measure_latency(dns_ms, http_start)),
                        dns_ms,
                        tls_ms,
                        ttfb_ms: Some(ttfb_ms),
                        cert_days_remaining,
                        error_code: Some("assertion_failed"),
                        error_message: Some(format!(
                            "JSON pointer '{ptr}' value did not match expected '{expected}'"
                        )),
                    };
                }
            }
        }
    }

    let latency_ms = measure_latency(dns_ms, http_start);
    let outcome = if latency_ms > t.degraded_ms {
        Outcome::Degraded
    } else {
        Outcome::Up
    };

    CheckResult {
        outcome,
        http_status: Some(status),
        latency_ms: Some(latency_ms),
        dns_ms,
        tls_ms,
        ttfb_ms: Some(ttfb_ms),
        cert_days_remaining,
        error_code: None,
        error_message: None,
    }
}
