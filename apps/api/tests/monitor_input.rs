use std::collections::BTreeMap;

use relaypulse_api::monitor_input::{
    validate_create, validate_patch, CreateMonitor, FieldError, PatchMonitor, PatchStatus,
};
use relaypulse_api::rbac::Env;

fn valid_create() -> CreateMonitor {
    CreateMonitor {
        name: "API Health".to_string(),
        url: "https://example.com/health".to_string(),
        environment: Env::Production,
        method: None,
        headers: None,
        body: None,
        interval_sec: 60,
        timeout_ms: None,
        expected_status_min: None,
        expected_status_max: None,
        expect_body_contains: None,
        expect_json_pointer: None,
        expect_json_value: None,
        degraded_ms: None,
        degraded_threshold: None,
        failure_threshold: None,
        recovery_threshold: None,
        is_public: None,
    }
}

fn assert_has_field(errors: &[FieldError], field: &str) {
    assert!(
        errors.iter().any(|e| e.field == field),
        "expected error for field '{field}', got: {errors:?}"
    );
}

#[test]
fn defaults_applied() {
    let mut input = valid_create();
    input.name = "  API Health  ".to_string();

    let valid = validate_create(input).expect("valid monitor");
    assert_eq!(valid.name, "API Health");
    assert_eq!(valid.url.as_str(), "https://example.com/health");
    assert_eq!(valid.environment, Env::Production);
    assert_eq!(valid.method, "GET");
    assert!(valid.headers.is_empty());
    assert_eq!(valid.body, None);
    assert_eq!(valid.interval_sec, 60);
    assert_eq!(valid.timeout_ms, 10_000);
    assert_eq!(valid.expected_status_min, 200);
    assert_eq!(valid.expected_status_max, 299);
    assert_eq!(valid.expect_body_contains, None);
    assert_eq!(valid.expect_json_pointer, None);
    assert_eq!(valid.expect_json_value, None);
    assert_eq!(valid.degraded_ms, 1500);
    assert_eq!(valid.degraded_threshold, 2);
    assert_eq!(valid.failure_threshold, 2);
    assert_eq!(valid.recovery_threshold, 2);
    assert!(!valid.is_public);
}

#[test]
fn method_is_normalised_to_uppercase() {
    for (raw, expected) in [("get", "GET"), ("head", "HEAD"), ("post", "POST"), ("PoSt", "POST")] {
        let mut input = valid_create();
        input.method = Some(raw.to_string());
        let valid = validate_create(input).expect("valid method");
        assert_eq!(valid.method, expected);
    }
}

#[test]
fn all_errors_reported_together() {
    let input = CreateMonitor {
        name: "   ".to_string(),
        url: "ftp://example.com".to_string(),
        environment: Env::Staging,
        method: Some("DELETE".to_string()),
        headers: Some(BTreeMap::from([("Host".to_string(), "evil.com".to_string())])),
        body: Some("x".repeat(10_241)),
        interval_sec: 45,
        timeout_ms: Some(500),
        expected_status_min: Some(99),
        expected_status_max: Some(600),
        expect_body_contains: None,
        expect_json_pointer: Some("no-slash".to_string()),
        expect_json_value: Some("ok".to_string()),
        degraded_ms: Some(50),
        degraded_threshold: Some(0),
        failure_threshold: Some(11),
        recovery_threshold: Some(0),
        is_public: None,
    };

    let errors = validate_create(input).expect_err("should fail");
    for field in [
        "name",
        "url",
        "method",
        "headers",
        "body",
        "interval_sec",
        "timeout_ms",
        "expected_status_min",
        "expected_status_max",
        "expect_json_pointer",
        "degraded_ms",
        "degraded_threshold",
        "failure_threshold",
        "recovery_threshold",
    ] {
        assert_has_field(&errors, field);
    }
}

#[test]
fn patch_with_environment_field_is_rejected_by_deserialization() {
    let json = r#"{"environment": "development"}"#;
    let res: Result<PatchMonitor, _> = serde_json::from_str(json);
    assert!(res.is_err(), "PatchMonitor must reject environment field");
}

#[test]
fn patch_empty_body_is_valid_noop() {
    let patch: PatchMonitor = serde_json::from_str("{}").expect("empty patch deserializes");
    let valid = validate_patch(patch).expect("empty patch is valid");
    assert_eq!(valid, Default::default());

    let patch_status: PatchMonitor =
        serde_json::from_str(r#"{"status": "paused"}"#).expect("paused status");
    let valid_status = validate_patch(patch_status).expect("valid status");
    assert_eq!(valid_status.status, Some(PatchStatus::Paused));
}

#[test]
fn name_length_limits() {
    let mut empty = valid_create();
    empty.name = "   ".to_string();
    assert_has_field(&validate_create(empty).unwrap_err(), "name");

    let mut too_long = valid_create();
    too_long.name = "a".repeat(101);
    assert_has_field(&validate_create(too_long).unwrap_err(), "name");

    let mut max_ok = valid_create();
    max_ok.name = format!("  {}  ", "a".repeat(100));
    let valid = validate_create(max_ok).expect("100 chars after trim is valid");
    assert_eq!(valid.name.len(), 100);
}

#[test]
fn url_parsed_via_ssrf() {
    for bad in [
        "ftp://example.com",
        "not a url",
        "http://user:pass@example.com/",
        &format!("https://example.com/{}", "a".repeat(2050)),
    ] {
        let mut input = valid_create();
        input.url = bad.to_string();
        assert_has_field(&validate_create(input).unwrap_err(), "url");
    }
}

#[test]
fn method_must_be_get_head_or_post() {
    for bad in ["PUT", "DELETE", "PATCH", "OPTIONS", ""] {
        let mut input = valid_create();
        input.method = Some(bad.to_string());
        assert_has_field(&validate_create(input).unwrap_err(), "method");
    }
}

#[test]
fn interval_sec_allowed_set() {
    for ok in [30, 60, 300, 900] {
        let mut input = valid_create();
        input.interval_sec = ok;
        assert!(validate_create(input).is_ok());
    }
    for bad in [0, 15, 45, 120, 600, 1800] {
        let mut input = valid_create();
        input.interval_sec = bad;
        assert_has_field(&validate_create(input).unwrap_err(), "interval_sec");
    }
}

#[test]
fn body_only_with_post_and_max_10kb() {
    let mut get_with_body = valid_create();
    get_with_body.method = Some("GET".to_string());
    get_with_body.body = Some("hello".to_string());
    assert_has_field(&validate_create(get_with_body).unwrap_err(), "body");

    let mut head_with_body = valid_create();
    head_with_body.method = Some("HEAD".to_string());
    head_with_body.body = Some("hello".to_string());
    assert_has_field(&validate_create(head_with_body).unwrap_err(), "body");

    let mut post_ok = valid_create();
    post_ok.method = Some("POST".to_string());
    post_ok.body = Some("x".repeat(10_240));
    assert!(validate_create(post_ok).is_ok());

    let mut post_too_big = valid_create();
    post_too_big.method = Some("POST".to_string());
    post_too_big.body = Some("x".repeat(10_241));
    assert_has_field(&validate_create(post_too_big).unwrap_err(), "body");
}

#[test]
fn headers_limits_and_forbidden_names() {
    // > 20 headers
    let mut too_many = valid_create();
    too_many.headers = Some(
        (0..21)
            .map(|i| (format!("X-Header-{i}"), "val".to_string()))
            .collect(),
    );
    assert_has_field(&validate_create(too_many).unwrap_err(), "headers");

    // 20 headers ok
    let mut twenty_ok = valid_create();
    twenty_ok.headers = Some(
        (0..20)
            .map(|i| (format!("X-Header-{i}"), "val".to_string()))
            .collect(),
    );
    assert!(validate_create(twenty_ok).is_ok());

    // invalid token names
    for bad_name in ["", "Bad Header", "X:Bad", "X/Bad", "X\nBad", "héader"] {
        let mut input = valid_create();
        input.headers = Some(BTreeMap::from([(bad_name.to_string(), "ok".to_string())]));
        assert_has_field(&validate_create(input).unwrap_err(), "headers");
    }

    // forbidden names (case-insensitive)
    for forbidden in [
        "host",
        "Host",
        "HOST",
        "content-length",
        "Content-Length",
        "transfer-encoding",
        "Transfer-Encoding",
        "connection",
        "Connection",
    ] {
        let mut input = valid_create();
        input.headers = Some(BTreeMap::from([(forbidden.to_string(), "ok".to_string())]));
        assert_has_field(&validate_create(input).unwrap_err(), "headers");
    }

    // value > 1024 bytes
    let mut val_too_big = valid_create();
    val_too_big.headers = Some(BTreeMap::from([(
        "X-Big".to_string(),
        "a".repeat(1025),
    )]));
    assert_has_field(&validate_create(val_too_big).unwrap_err(), "headers");

    let mut val_ok = valid_create();
    val_ok.headers = Some(BTreeMap::from([(
        "X-Ok".to_string(),
        "a".repeat(1024),
    )]));
    assert!(validate_create(val_ok).is_ok());
}

#[test]
fn expected_status_range_limits() {
    let mut min_low = valid_create();
    min_low.expected_status_min = Some(99);
    assert_has_field(&validate_create(min_low).unwrap_err(), "expected_status_min");

    let mut max_high = valid_create();
    max_high.expected_status_max = Some(600);
    assert_has_field(&validate_create(max_high).unwrap_err(), "expected_status_max");

    let mut inverted = valid_create();
    inverted.expected_status_min = Some(300);
    inverted.expected_status_max = Some(200);
    assert_has_field(&validate_create(inverted).unwrap_err(), "expected_status_min");

    let mut equal_ok = valid_create();
    equal_ok.expected_status_min = Some(204);
    equal_ok.expected_status_max = Some(204);
    assert!(validate_create(equal_ok).is_ok());
}

#[test]
fn threshold_limits() {
    for bad in [0, -1, 11] {
        let mut d = valid_create();
        d.degraded_threshold = Some(bad);
        assert_has_field(&validate_create(d).unwrap_err(), "degraded_threshold");

        let mut f = valid_create();
        f.failure_threshold = Some(bad);
        assert_has_field(&validate_create(f).unwrap_err(), "failure_threshold");

        let mut r = valid_create();
        r.recovery_threshold = Some(bad);
        assert_has_field(&validate_create(r).unwrap_err(), "recovery_threshold");
    }

    let mut bounds_ok = valid_create();
    bounds_ok.degraded_threshold = Some(1);
    bounds_ok.failure_threshold = Some(10);
    bounds_ok.recovery_threshold = Some(1);
    assert!(validate_create(bounds_ok).is_ok());
}

#[test]
fn timeout_and_degraded_ms_limits() {
    let mut t_low = valid_create();
    t_low.timeout_ms = Some(999);
    assert_has_field(&validate_create(t_low).unwrap_err(), "timeout_ms");

    let mut t_high = valid_create();
    t_high.timeout_ms = Some(15_001);
    assert_has_field(&validate_create(t_high).unwrap_err(), "timeout_ms");

    let mut d_low = valid_create();
    d_low.degraded_ms = Some(99);
    assert_has_field(&validate_create(d_low).unwrap_err(), "degraded_ms");

    let mut d_above_timeout = valid_create();
    d_above_timeout.timeout_ms = Some(2000);
    d_above_timeout.degraded_ms = Some(2001);
    assert_has_field(&validate_create(d_above_timeout).unwrap_err(), "degraded_ms");

    let mut d_eq_timeout = valid_create();
    d_eq_timeout.timeout_ms = Some(2000);
    d_eq_timeout.degraded_ms = Some(2000);
    assert!(validate_create(d_eq_timeout).is_ok());
}

#[test]
fn json_pointer_and_value_rules() {
    let mut bad_ptr = valid_create();
    bad_ptr.expect_json_pointer = Some("status".to_string());
    assert_has_field(&validate_create(bad_ptr).unwrap_err(), "expect_json_pointer");

    let mut empty_ptr_ok = valid_create();
    empty_ptr_ok.expect_json_pointer = Some(String::new());
    assert!(validate_create(empty_ptr_ok).is_ok());

    let mut val_without_ptr = valid_create();
    val_without_ptr.expect_json_value = Some("ok".to_string());
    assert_has_field(&validate_create(val_without_ptr).unwrap_err(), "expect_json_value");

    let mut val_with_empty_ptr = valid_create();
    val_with_empty_ptr.expect_json_pointer = Some(String::new());
    val_with_empty_ptr.expect_json_value = Some("ok".to_string());
    assert_has_field(&validate_create(val_with_empty_ptr).unwrap_err(), "expect_json_value");

    let mut val_with_ptr_ok = valid_create();
    val_with_ptr_ok.expect_json_pointer = Some("/status".to_string());
    val_with_ptr_ok.expect_json_value = Some("ok".to_string());
    assert!(validate_create(val_with_ptr_ok).is_ok());
}

#[test]
fn patch_validation_rules() {
    let bad_patch = PatchMonitor {
        name: Some("  ".to_string()),
        url: Some("ftp://bad".to_string()),
        method: Some("DELETE".to_string()),
        interval_sec: Some(42),
        timeout_ms: Some(20_000),
        degraded_ms: Some(50),
        expected_status_min: Some(500),
        expected_status_max: Some(200),
        degraded_threshold: Some(0),
        failure_threshold: Some(11),
        recovery_threshold: Some(0),
        expect_json_pointer: Some("bad".to_string()),
        headers: Some(BTreeMap::from([("Host".to_string(), "x".to_string())])),
        body: Some("x".repeat(10_241)),
        ..Default::default()
    };

    let errors = validate_patch(bad_patch).expect_err("should fail");
    for field in [
        "name",
        "url",
        "method",
        "interval_sec",
        "timeout_ms",
        "degraded_ms",
        "expected_status_min",
        "expect_json_pointer",
        "degraded_threshold",
        "failure_threshold",
        "recovery_threshold",
        "headers",
        "body",
    ] {
        assert_has_field(&errors, field);
    }
}
