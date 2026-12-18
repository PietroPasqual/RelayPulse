//! Pure monitor input validation (no I/O).

use std::collections::BTreeMap;

use serde::Deserialize;
use url::Url;

use crate::rbac::Env;
use crate::ssrf;

const MAX_NAME_CHARS: usize = 100;
const MAX_BODY_BYTES: usize = 10 * 1024;
const MAX_HEADERS: usize = 20;
const MAX_HEADER_VALUE_BYTES: usize = 1024;
const DEFAULT_TIMEOUT_MS: i32 = 10_000;
const MIN_TIMEOUT_MS: i32 = 1_000;
const MAX_TIMEOUT_MS: i32 = 15_000;
const DEFAULT_DEGRADED_MS: i32 = 1_500;
const MIN_DEGRADED_MS: i32 = 100;
const DEFAULT_STATUS_MIN: i32 = 200;
const DEFAULT_STATUS_MAX: i32 = 299;
const MIN_STATUS_CODE: i32 = 100;
const MAX_STATUS_CODE: i32 = 599;
const DEFAULT_THRESHOLD: i32 = 2;
const MIN_THRESHOLD: i32 = 1;
const MAX_THRESHOLD: i32 = 10;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreateMonitor {
    pub name: String,
    pub url: String,
    pub environment: Env,
    pub method: Option<String>,
    pub headers: Option<BTreeMap<String, String>>,
    pub body: Option<String>,
    pub interval_sec: i32,
    pub timeout_ms: Option<i32>,
    pub expected_status_min: Option<i32>,
    pub expected_status_max: Option<i32>,
    pub expect_body_contains: Option<String>,
    pub expect_json_pointer: Option<String>,
    pub expect_json_value: Option<String>,
    pub degraded_ms: Option<i32>,
    pub degraded_threshold: Option<i32>,
    pub failure_threshold: Option<i32>,
    pub recovery_threshold: Option<i32>,
    pub is_public: Option<bool>,
}

#[derive(Debug, Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct PatchMonitor {
    pub name: Option<String>,
    pub url: Option<String>,
    pub method: Option<String>,
    pub headers: Option<BTreeMap<String, String>>,
    pub body: Option<String>,
    pub interval_sec: Option<i32>,
    pub timeout_ms: Option<i32>,
    pub expected_status_min: Option<i32>,
    pub expected_status_max: Option<i32>,
    pub expect_body_contains: Option<String>,
    pub expect_json_pointer: Option<String>,
    pub expect_json_value: Option<String>,
    pub degraded_ms: Option<i32>,
    pub degraded_threshold: Option<i32>,
    pub failure_threshold: Option<i32>,
    pub recovery_threshold: Option<i32>,
    pub is_public: Option<bool>,
    pub status: Option<PatchStatus>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PatchStatus {
    Paused,
    Active,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidMonitor {
    pub name: String,
    pub url: Url,
    pub environment: Env,
    pub method: String,
    pub headers: BTreeMap<String, String>,
    pub body: Option<String>,
    pub interval_sec: i32,
    pub timeout_ms: i32,
    pub expected_status_min: i32,
    pub expected_status_max: i32,
    pub expect_body_contains: Option<String>,
    pub expect_json_pointer: Option<String>,
    pub expect_json_value: Option<String>,
    pub degraded_ms: i32,
    pub degraded_threshold: i32,
    pub failure_threshold: i32,
    pub recovery_threshold: i32,
    pub is_public: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ValidPatch {
    pub name: Option<String>,
    pub url: Option<Url>,
    pub method: Option<String>,
    pub headers: Option<BTreeMap<String, String>>,
    pub body: Option<String>,
    pub interval_sec: Option<i32>,
    pub timeout_ms: Option<i32>,
    pub expected_status_min: Option<i32>,
    pub expected_status_max: Option<i32>,
    pub expect_body_contains: Option<String>,
    pub expect_json_pointer: Option<String>,
    pub expect_json_value: Option<String>,
    pub degraded_ms: Option<i32>,
    pub degraded_threshold: Option<i32>,
    pub failure_threshold: Option<i32>,
    pub recovery_threshold: Option<i32>,
    pub is_public: Option<bool>,
    pub status: Option<PatchStatus>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FieldError {
    pub field: &'static str,
    pub message: String,
}

impl FieldError {
    fn new(field: &'static str, message: impl Into<String>) -> Self {
        Self {
            field,
            message: message.into(),
        }
    }
}

pub fn validate_create(input: CreateMonitor) -> Result<ValidMonitor, Vec<FieldError>> {
    let mut errors = Vec::new();

    let name = validate_name(&input.name, &mut errors);
    let url = validate_url(&input.url, &mut errors);

    let method_raw = input.method.as_deref().unwrap_or("GET");
    let method = validate_method(method_raw, &mut errors);

    if !matches!(input.interval_sec, 30 | 60 | 300 | 900) {
        errors.push(FieldError::new(
            "interval_sec",
            "interval_sec must be one of 30, 60, 300, 900",
        ));
    }

    if let Some(ref body) = input.body {
        if method.as_deref() != Some("POST") {
            errors.push(FieldError::new(
                "body",
                "body is only allowed when method is POST",
            ));
        }
        if body.len() > MAX_BODY_BYTES {
            errors.push(FieldError::new("body", "body must be at most 10240 bytes"));
        }
    }

    let headers = input.headers.unwrap_or_default();
    validate_headers(&headers, &mut errors);

    let timeout_ms = input.timeout_ms.unwrap_or(DEFAULT_TIMEOUT_MS);
    if !(MIN_TIMEOUT_MS..=MAX_TIMEOUT_MS).contains(&timeout_ms) {
        errors.push(FieldError::new(
            "timeout_ms",
            "timeout_ms must be between 1000 and 15000",
        ));
    }

    let degraded_ms = input.degraded_ms.unwrap_or(DEFAULT_DEGRADED_MS);
    let max_degraded = timeout_ms.clamp(MIN_TIMEOUT_MS, MAX_TIMEOUT_MS);
    if degraded_ms < MIN_DEGRADED_MS || degraded_ms > max_degraded {
        errors.push(FieldError::new(
            "degraded_ms",
            "degraded_ms must be between 100 and timeout_ms",
        ));
    }

    let expected_status_min = input.expected_status_min.unwrap_or(DEFAULT_STATUS_MIN);
    let expected_status_max = input.expected_status_max.unwrap_or(DEFAULT_STATUS_MAX);
    validate_status_range(Some(expected_status_min), Some(expected_status_max), &mut errors);

    let degraded_threshold = input.degraded_threshold.unwrap_or(DEFAULT_THRESHOLD);
    validate_threshold("degraded_threshold", degraded_threshold, &mut errors);

    let failure_threshold = input.failure_threshold.unwrap_or(DEFAULT_THRESHOLD);
    validate_threshold("failure_threshold", failure_threshold, &mut errors);

    let recovery_threshold = input.recovery_threshold.unwrap_or(DEFAULT_THRESHOLD);
    validate_threshold("recovery_threshold", recovery_threshold, &mut errors);

    if let Some(ref ptr) = input.expect_json_pointer {
        if !ptr.is_empty() && !ptr.starts_with('/') {
            errors.push(FieldError::new(
                "expect_json_pointer",
                "expect_json_pointer must be empty or start with '/'",
            ));
        }
    }

    if input.expect_json_value.is_some()
        && input
            .expect_json_pointer
            .as_deref()
            .unwrap_or("")
            .is_empty()
    {
        errors.push(FieldError::new(
            "expect_json_value",
            "expect_json_value requires a non-empty expect_json_pointer",
        ));
    }

    if !errors.is_empty() {
        return Err(errors);
    }

    Ok(ValidMonitor {
        name: name.expect("validated"),
        url: url.expect("validated"),
        environment: input.environment,
        method: method.expect("validated"),
        headers,
        body: input.body,
        interval_sec: input.interval_sec,
        timeout_ms,
        expected_status_min,
        expected_status_max,
        expect_body_contains: input.expect_body_contains,
        expect_json_pointer: input.expect_json_pointer,
        expect_json_value: input.expect_json_value,
        degraded_ms,
        degraded_threshold,
        failure_threshold,
        recovery_threshold,
        is_public: input.is_public.unwrap_or(false),
    })
}

pub fn validate_patch(input: PatchMonitor) -> Result<ValidPatch, Vec<FieldError>> {
    let mut errors = Vec::new();

    let name = input
        .name
        .as_deref()
        .and_then(|n| validate_name(n, &mut errors));
    let url = input
        .url
        .as_deref()
        .and_then(|u| validate_url(u, &mut errors));
    let method = input
        .method
        .as_deref()
        .and_then(|m| validate_method(m, &mut errors));

    if let Some(interval) = input.interval_sec {
        if !matches!(interval, 30 | 60 | 300 | 900) {
            errors.push(FieldError::new(
                "interval_sec",
                "interval_sec must be one of 30, 60, 300, 900",
            ));
        }
    }

    if let Some(ref body) = input.body {
        if let Some(ref m) = method {
            if m != "POST" {
                errors.push(FieldError::new(
                    "body",
                    "body is only allowed when method is POST",
                ));
            }
        }
        if body.len() > MAX_BODY_BYTES {
            errors.push(FieldError::new("body", "body must be at most 10240 bytes"));
        }
    }

    if let Some(ref headers) = input.headers {
        validate_headers(headers, &mut errors);
    }

    if let Some(timeout_ms) = input.timeout_ms {
        if !(MIN_TIMEOUT_MS..=MAX_TIMEOUT_MS).contains(&timeout_ms) {
            errors.push(FieldError::new(
                "timeout_ms",
                "timeout_ms must be between 1000 and 15000",
            ));
        }
    }

    if let Some(degraded_ms) = input.degraded_ms {
        let max_degraded = input
            .timeout_ms
            .unwrap_or(MAX_TIMEOUT_MS)
            .clamp(MIN_TIMEOUT_MS, MAX_TIMEOUT_MS);
        if degraded_ms < MIN_DEGRADED_MS || degraded_ms > max_degraded {
            errors.push(FieldError::new(
                "degraded_ms",
                "degraded_ms must be between 100 and timeout_ms",
            ));
        }
    }

    validate_status_range(input.expected_status_min, input.expected_status_max, &mut errors);

    if let Some(t) = input.degraded_threshold {
        validate_threshold("degraded_threshold", t, &mut errors);
    }
    if let Some(t) = input.failure_threshold {
        validate_threshold("failure_threshold", t, &mut errors);
    }
    if let Some(t) = input.recovery_threshold {
        validate_threshold("recovery_threshold", t, &mut errors);
    }

    if let Some(ref ptr) = input.expect_json_pointer {
        if !ptr.is_empty() && !ptr.starts_with('/') {
            errors.push(FieldError::new(
                "expect_json_pointer",
                "expect_json_pointer must be empty or start with '/'",
            ));
        }
    }

    if input.expect_json_value.is_some()
        && matches!(input.expect_json_pointer.as_deref(), Some(""))
    {
        errors.push(FieldError::new(
            "expect_json_value",
            "expect_json_value requires a non-empty expect_json_pointer",
        ));
    }

    if !errors.is_empty() {
        return Err(errors);
    }

    Ok(ValidPatch {
        name,
        url,
        method,
        headers: input.headers,
        body: input.body,
        interval_sec: input.interval_sec,
        timeout_ms: input.timeout_ms,
        expected_status_min: input.expected_status_min,
        expected_status_max: input.expected_status_max,
        expect_body_contains: input.expect_body_contains,
        expect_json_pointer: input.expect_json_pointer,
        expect_json_value: input.expect_json_value,
        degraded_ms: input.degraded_ms,
        degraded_threshold: input.degraded_threshold,
        failure_threshold: input.failure_threshold,
        recovery_threshold: input.recovery_threshold,
        is_public: input.is_public,
        status: input.status,
    })
}

fn validate_name(raw: &str, errors: &mut Vec<FieldError>) -> Option<String> {
    let trimmed = raw.trim();
    let len = trimmed.chars().count();
    if len == 0 || len > MAX_NAME_CHARS {
        errors.push(FieldError::new(
            "name",
            "name must be between 1 and 100 characters",
        ));
        None
    } else {
        Some(trimmed.to_string())
    }
}

fn validate_url(raw: &str, errors: &mut Vec<FieldError>) -> Option<Url> {
    match ssrf::parse_target(raw) {
        Ok(url) => Some(url),
        Err(e) => {
            errors.push(FieldError::new("url", e.to_string()));
            None
        }
    }
}

fn validate_method(raw: &str, errors: &mut Vec<FieldError>) -> Option<String> {
    let upper = raw.to_ascii_uppercase();
    if matches!(upper.as_str(), "GET" | "HEAD" | "POST") {
        Some(upper)
    } else {
        errors.push(FieldError::new(
            "method",
            "method must be one of GET, HEAD, POST",
        ));
        None
    }
}

fn validate_headers(headers: &BTreeMap<String, String>, errors: &mut Vec<FieldError>) {
    if headers.len() > MAX_HEADERS {
        errors.push(FieldError::new(
            "headers",
            "headers must contain at most 20 entries",
        ));
    }
    for (name, value) in headers {
        if !is_valid_http_token(name) {
            errors.push(FieldError::new(
                "headers",
                format!("invalid header name '{name}'"),
            ));
        } else if is_forbidden_header(name) {
            errors.push(FieldError::new(
                "headers",
                format!("header '{name}' is forbidden"),
            ));
        }
        if value.len() > MAX_HEADER_VALUE_BYTES {
            errors.push(FieldError::new(
                "headers",
                format!("header '{name}' value exceeds 1024 bytes"),
            ));
        }
    }
}

fn validate_status_range(
    min: Option<i32>,
    max: Option<i32>,
    errors: &mut Vec<FieldError>,
) {
    if let Some(min_val) = min {
        if !(MIN_STATUS_CODE..=MAX_STATUS_CODE).contains(&min_val) {
            errors.push(FieldError::new(
                "expected_status_min",
                "expected_status_min must be between 100 and 599",
            ));
        }
    }
    if let Some(max_val) = max {
        if !(MIN_STATUS_CODE..=MAX_STATUS_CODE).contains(&max_val) {
            errors.push(FieldError::new(
                "expected_status_max",
                "expected_status_max must be between 100 and 599",
            ));
        }
    }
    if let (Some(min_val), Some(max_val)) = (min, max) {
        if min_val > max_val {
            errors.push(FieldError::new(
                "expected_status_min",
                "expected_status_min must be less than or equal to expected_status_max",
            ));
        }
    }
}

fn validate_threshold(field: &'static str, value: i32, errors: &mut Vec<FieldError>) {
    if !(MIN_THRESHOLD..=MAX_THRESHOLD).contains(&value) {
        errors.push(FieldError::new(
            field,
            format!("{field} must be between 1 and 10"),
        ));
    }
}

fn is_valid_http_token(name: &str) -> bool {
    !name.is_empty()
        && name.bytes().all(|b| {
            b.is_ascii_alphanumeric()
                || matches!(
                    b,
                    b'!' | b'#'
                        | b'$'
                        | b'%'
                        | b'&'
                        | b'\''
                        | b'*'
                        | b'+'
                        | b'-'
                        | b'.'
                        | b'^'
                        | b'_'
                        | b'`'
                        | b'|'
                        | b'~'
                )
        })
}

fn is_forbidden_header(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "host" | "content-length" | "transfer-encoding" | "connection"
    )
}
