use std::{collections::BTreeMap, fmt};

use aes_gcm::{
    aead::{Aead, AeadCore, KeyInit, OsRng},
    Aes256Gcm, Nonce,
};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use thiserror::Error;

const VERSION_V1: u8 = 0x01;
const KEY_LEN: usize = 32;
const NONCE_LEN: usize = 12;
const TAG_LEN: usize = 16;

#[derive(Debug, Error)]
pub enum CryptoError {
    #[error("invalid base64 key: {0}")]
    InvalidBase64(#[from] base64::DecodeError),
    #[error("key must decode to {expected} bytes, got {actual}")]
    InvalidKeyLength { expected: usize, actual: usize },
    #[error("encryption failed")]
    EncryptionFailed,
    #[error("decryption failed")]
    DecryptionFailed,
    #[error("encrypted blob too short")]
    TruncatedBlob,
    #[error("unsupported cipher version: {0:#04x}")]
    UnsupportedVersion(u8),
    #[error("header serialization error: {0}")]
    Serialization(#[from] serde_json::Error),
}

#[derive(Clone)]
pub struct HeaderCipher {
    cipher: Aes256Gcm,
}

impl fmt::Debug for HeaderCipher {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HeaderCipher").finish_non_exhaustive()
    }
}

impl HeaderCipher {
    pub fn from_base64(encoded: &str) -> Result<Self, CryptoError> {
        let raw = STANDARD.decode(encoded.trim())?;
        if raw.len() != KEY_LEN {
            return Err(CryptoError::InvalidKeyLength {
                expected: KEY_LEN,
                actual: raw.len(),
            });
        }
        let cipher = Aes256Gcm::new_from_slice(&raw).map_err(|_| CryptoError::InvalidKeyLength {
            expected: KEY_LEN,
            actual: raw.len(),
        })?;
        Ok(Self { cipher })
    }

    fn encrypt_bytes(&self, plaintext: &[u8]) -> Result<Vec<u8>, CryptoError> {
        let nonce = Aes256Gcm::generate_nonce(&mut OsRng);
        let ciphertext = self
            .cipher
            .encrypt(&nonce, plaintext)
            .map_err(|_| CryptoError::EncryptionFailed)?;

        let mut out = Vec::with_capacity(1 + NONCE_LEN + ciphertext.len());
        out.push(VERSION_V1);
        out.extend_from_slice(nonce.as_slice());
        out.extend_from_slice(&ciphertext);
        Ok(out)
    }

    fn decrypt_bytes(&self, blob: &[u8]) -> Result<Vec<u8>, CryptoError> {
        let Some((&version, rest)) = blob.split_first() else {
            return Err(CryptoError::TruncatedBlob);
        };
        if version != VERSION_V1 {
            return Err(CryptoError::UnsupportedVersion(version));
        }
        if rest.len() < NONCE_LEN + TAG_LEN {
            return Err(CryptoError::TruncatedBlob);
        }
        let (nonce_bytes, ciphertext) = rest.split_at(NONCE_LEN);
        let nonce = Nonce::from_slice(nonce_bytes);
        self.cipher
            .decrypt(nonce, ciphertext)
            .map_err(|_| CryptoError::DecryptionFailed)
    }

    pub fn encrypt(&self, headers: &BTreeMap<String, String>) -> Result<Vec<u8>, CryptoError> {
        let plaintext = serde_json::to_vec(headers)?;
        self.encrypt_bytes(&plaintext)
    }

    pub fn decrypt(&self, blob: &[u8]) -> Result<BTreeMap<String, String>, CryptoError> {
        let plaintext = self.decrypt_bytes(blob)?;
        let headers = serde_json::from_slice(&plaintext)?;
        Ok(headers)
    }

    pub fn encrypt_secret(&self, secret: &str) -> Result<Vec<u8>, CryptoError> {
        self.encrypt_bytes(secret.as_bytes())
    }

    pub fn decrypt_secret(&self, blob: &[u8]) -> Result<String, CryptoError> {
        let plaintext = self.decrypt_bytes(blob)?;
        String::from_utf8(plaintext).map_err(|_| CryptoError::DecryptionFailed)
    }
}
