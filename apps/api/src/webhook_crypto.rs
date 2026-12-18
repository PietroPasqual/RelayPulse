use hmac::{Hmac, Mac};
use rand::{rngs::OsRng, RngCore};
use sha2::Sha256;

type HmacSha256 = Hmac<Sha256>;

/// Generates a 32-byte cryptographically random webhook signing secret
/// encoded as lowercase hex with a `"whsec_"` prefix.
pub fn generate_secret() -> String {
    let mut bytes = [0u8; 32];
    OsRng.fill_bytes(&mut bytes);
    format!("whsec_{}", hex::encode(bytes))
}

/// Computes `HMAC-SHA256(secret, "<timestamp>.<body>")` and returns lowercase hex.
pub fn sign_payload(secret: &str, timestamp: i64, body: &[u8]) -> String {
    let mut mac =
        HmacSha256::new_from_slice(secret.as_bytes()).expect("HMAC-SHA256 accepts any key length");
    mac.update(timestamp.to_string().as_bytes());
    mac.update(b".");
    mac.update(body);
    hex::encode(mac.finalize().into_bytes())
}

/// Builds the `X-RelayPulse-Signature` header value:
/// `"t={timestamp},v1={sig_primary}"` or `"t={timestamp},v1={sig_primary},v1={sig_prev}"`.
pub fn build_signature_header(
    timestamp: i64,
    primary: &str,
    previous: Option<&str>,
    body: &[u8],
) -> String {
    let sig_primary = sign_payload(primary, timestamp, body);
    match previous {
        Some(prev) => {
            let sig_prev = sign_payload(prev, timestamp, body);
            format!("t={timestamp},v1={sig_primary},v1={sig_prev}")
        }
        None => format!("t={timestamp},v1={sig_primary}"),
    }
}

/// Verifies an `X-RelayPulse-Signature` header against `secret` and `body`,
/// checking that `|now - timestamp| <= tolerance_secs` and at least one `v1`
/// signature matches in constant time.
pub fn verify_signature(
    header: &str,
    secret: &str,
    body: &[u8],
    now: i64,
    tolerance_secs: i64,
) -> bool {
    if tolerance_secs < 0 {
        return false;
    }

    let mut timestamp: Option<i64> = None;
    let mut signatures: Vec<&str> = Vec::new();

    for part in header.split(',') {
        let part = part.trim();
        if let Some(ts_str) = part.strip_prefix("t=") {
            match ts_str.parse::<i64>() {
                Ok(ts) => timestamp = Some(ts),
                Err(_) => return false,
            }
        } else if let Some(sig) = part.strip_prefix("v1=") {
            signatures.push(sig);
        }
    }

    let Some(ts) = timestamp else {
        return false;
    };

    if (now as i128 - ts as i128).abs() > tolerance_secs as i128 {
        return false;
    }

    let ts_str = ts.to_string();
    for sig_hex in signatures {
        let Ok(sig_bytes) = hex::decode(sig_hex) else {
            continue;
        };
        let mut mac = HmacSha256::new_from_slice(secret.as_bytes())
            .expect("HMAC-SHA256 accepts any key length");
        mac.update(ts_str.as_bytes());
        mac.update(b".");
        mac.update(body);
        if mac.verify_slice(&sig_bytes).is_ok() {
            return true;
        }
    }

    false
}
