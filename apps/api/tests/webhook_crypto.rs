use relaypulse_api::webhook_crypto::{
    build_signature_header, generate_secret, sign_payload, verify_signature,
};

#[test]
fn sign_and_verify_roundtrip() {
    let secret = generate_secret();
    assert!(secret.starts_with("whsec_"));
    // "whsec_" (6 chars) + 32 bytes hex-encoded (64 chars) = 70 chars
    assert_eq!(secret.len(), 70);

    let ts = 1_700_000_000_i64;
    let body = br#"{"event":"incident.opened","id":"123"}"#;

    let sig = sign_payload(&secret, ts, body);
    assert_eq!(sig.len(), 64);

    let header = build_signature_header(ts, &secret, None, body);
    assert_eq!(header, format!("t={ts},v1={sig}"));

    assert!(verify_signature(&header, &secret, body, ts + 10, 300));
    assert!(verify_signature(&header, &secret, body, ts - 10, 300));
    assert!(!verify_signature(&header, "whsec_wrong", body, ts + 10, 300));
}

#[test]
fn dual_secret_header_verifies_both_keys() {
    let primary = generate_secret();
    let previous = generate_secret();
    let unrelated = generate_secret();
    let ts = 1_700_000_100_i64;
    let body = br#"{"event":"incident.resolved"}"#;

    let header = build_signature_header(ts, &primary, Some(&previous), body);
    let parts: Vec<&str> = header.split(',').collect();
    assert_eq!(parts.len(), 3);
    assert!(parts[0].starts_with("t="));
    assert!(parts[1].starts_with("v1="));
    assert!(parts[2].starts_with("v1="));

    assert!(verify_signature(&header, &primary, body, ts, 300));
    assert!(verify_signature(&header, &previous, body, ts, 300));
    assert!(!verify_signature(&header, &unrelated, body, ts, 300));
}

#[test]
fn expired_timestamp_rejected() {
    let secret = generate_secret();
    let ts = 1_700_000_000_i64;
    let body = br#"{"event":"webhook.test"}"#;
    let header = build_signature_header(ts, &secret, None, body);

    // Within tolerance (boundary inclusive)
    assert!(verify_signature(&header, &secret, body, ts + 300, 300));
    assert!(verify_signature(&header, &secret, body, ts - 300, 300));

    // Outside tolerance (both past and future)
    assert!(!verify_signature(&header, &secret, body, ts + 301, 300));
    assert!(!verify_signature(&header, &secret, body, ts - 301, 300));
}

#[test]
fn tampered_body_rejected() {
    let secret = generate_secret();
    let ts = 1_700_000_000_i64;
    let body = br#"{"amount":100}"#;
    let tampered = br#"{"amount":999}"#;

    let header = build_signature_header(ts, &secret, None, body);
    assert!(!verify_signature(&header, &secret, tampered, ts, 300));
}
