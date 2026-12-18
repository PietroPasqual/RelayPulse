use std::collections::BTreeMap;

use base64::{engine::general_purpose::STANDARD, Engine as _};
use relaypulse_api::{crypto::HeaderCipher, Config};

fn test_key_b64() -> String {
    STANDARD.encode([0x42u8; 32])
}

fn other_key_b64() -> String {
    STANDARD.encode([0x24u8; 32])
}

#[test]
fn roundtrip() {
    let cipher = HeaderCipher::from_base64(&test_key_b64()).unwrap();
    let mut headers = BTreeMap::new();
    headers.insert("Authorization".to_string(), "Bearer secret-token".to_string());
    headers.insert("X-Custom".to_string(), "value-123".to_string());

    let blob = cipher.encrypt(&headers).unwrap();
    assert_eq!(blob[0], 0x01);
    let decrypted = cipher.decrypt(&blob).unwrap();
    assert_eq!(decrypted, headers);
}

#[test]
fn ciphertext_does_not_contain_plaintext() {
    let cipher = HeaderCipher::from_base64(&test_key_b64()).unwrap();
    let mut headers = BTreeMap::new();
    headers.insert(
        "X-Api-Key".to_string(),
        "super-secret-plaintext-value-999".to_string(),
    );

    let blob = cipher.encrypt(&headers).unwrap();
    assert!(
        !blob
            .windows(b"super-secret-plaintext-value-999".len())
            .any(|w| w == b"super-secret-plaintext-value-999")
    );
    assert!(
        !blob
            .windows(b"X-Api-Key".len())
            .any(|w| w == b"X-Api-Key")
    );
}

#[test]
fn same_input_encrypts_differently() {
    let cipher = HeaderCipher::from_base64(&test_key_b64()).unwrap();
    let mut headers = BTreeMap::new();
    headers.insert("X-Token".to_string(), "same-secret".to_string());

    let blob1 = cipher.encrypt(&headers).unwrap();
    let blob2 = cipher.encrypt(&headers).unwrap();

    assert_ne!(blob1, blob2);
    // Nonces (bytes 1..13) must differ
    assert_ne!(&blob1[1..13], &blob2[1..13]);
    assert_eq!(cipher.decrypt(&blob1).unwrap(), headers);
    assert_eq!(cipher.decrypt(&blob2).unwrap(), headers);
}

#[test]
fn tampered_ciphertext_rejected() {
    let cipher = HeaderCipher::from_base64(&test_key_b64()).unwrap();
    let mut headers = BTreeMap::new();
    headers.insert("Authorization".to_string(), "Bearer abc".to_string());

    let mut blob = cipher.encrypt(&headers).unwrap();
    let last = blob.len() - 1;
    blob[last] ^= 0xff;

    assert!(cipher.decrypt(&blob).is_err());
}

#[test]
fn wrong_key_rejected() {
    let cipher1 = HeaderCipher::from_base64(&test_key_b64()).unwrap();
    let cipher2 = HeaderCipher::from_base64(&other_key_b64()).unwrap();
    let mut headers = BTreeMap::new();
    headers.insert("Authorization".to_string(), "Bearer abc".to_string());

    let blob = cipher1.encrypt(&headers).unwrap();
    assert!(cipher2.decrypt(&blob).is_err());
}

#[test]
fn unknown_version_byte_rejected() {
    let cipher = HeaderCipher::from_base64(&test_key_b64()).unwrap();
    let mut headers = BTreeMap::new();
    headers.insert("Authorization".to_string(), "Bearer abc".to_string());

    let mut blob = cipher.encrypt(&headers).unwrap();
    blob[0] = 0x02;

    assert!(cipher.decrypt(&blob).is_err());
}

#[test]
fn truncated_blob_rejected() {
    let cipher = HeaderCipher::from_base64(&test_key_b64()).unwrap();
    let mut headers = BTreeMap::new();
    headers.insert("Authorization".to_string(), "Bearer abc".to_string());

    let blob = cipher.encrypt(&headers).unwrap();
    // Empty, version-only, and shorter than 1 + 12 + 16
    assert!(cipher.decrypt(&[]).is_err());
    assert!(cipher.decrypt(&[0x01]).is_err());
    assert!(cipher.decrypt(&blob[..1 + 12 + 15]).is_err());
}

#[test]
fn key_must_be_32_bytes() {
    let too_short = STANDARD.encode([0x11u8; 16]);
    let too_long = STANDARD.encode([0x11u8; 64]);
    assert!(HeaderCipher::from_base64(&too_short).is_err());
    assert!(HeaderCipher::from_base64(&too_long).is_err());
    assert!(HeaderCipher::from_base64("not!valid!base64").is_err());
    assert!(HeaderCipher::from_base64("").is_err());
}

#[test]
fn config_requires_key() {
    std::env::set_var("DATABASE_URL", "postgres://localhost/test");
    std::env::set_var("JWT_JWKS_URL", "https://example.com/.well-known/jwks.json");
    std::env::set_var("JWT_AUDIENCE", "relaypulse");
    std::env::remove_var("MONITOR_HEADERS_KEY");

    let err = Config::from_env().unwrap_err();
    assert!(
        err.contains("MONITOR_HEADERS_KEY"),
        "expected error mentioning MONITOR_HEADERS_KEY, got: {err}"
    );

    std::env::set_var("MONITOR_HEADERS_KEY", STANDARD.encode([0x11u8; 16]));
    let err = Config::from_env().unwrap_err();
    assert!(
        err.contains("MONITOR_HEADERS_KEY"),
        "expected error mentioning MONITOR_HEADERS_KEY, got: {err}"
    );

    std::env::set_var("MONITOR_HEADERS_KEY", test_key_b64());
    let cfg = Config::from_env().unwrap();
    let mut headers = BTreeMap::new();
    headers.insert("X-Test".to_string(), "ok".to_string());
    let blob = cfg.monitor_headers_key.encrypt(&headers).unwrap();
    assert_eq!(cfg.monitor_headers_key.decrypt(&blob).unwrap(), headers);
}
