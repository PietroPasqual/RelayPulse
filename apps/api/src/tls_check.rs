use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use thiserror::Error;
use tokio::net::TcpStream;
use tokio_rustls::rustls::pki_types::ServerName;
use tokio_rustls::rustls::{ClientConfig, RootCertStore};
use tokio_rustls::TlsConnector;
use x509_parser::prelude::{FromDer, X509Certificate};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TlsCertInfo {
    pub tls_ms: u32,
    pub days_remaining: i64,
}

#[derive(Debug, Error)]
pub enum TlsCheckError {
    #[error("invalid server name: {0}")]
    InvalidServerName(String),
    #[error("TLS handshake timed out")]
    Timeout,
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("no peer certificate presented")]
    NoPeerCert,
    #[error("failed to parse X.509 certificate: {0}")]
    X509(String),
}

pub fn expiry_bucket(days_remaining: i64) -> Option<i32> {
    if days_remaining <= 7 {
        Some(7)
    } else if days_remaining <= 14 {
        Some(14)
    } else {
        None
    }
}

pub fn days_until_expiry(der: &[u8], now_unix: i64) -> Result<i64, TlsCheckError> {
    let (_, cert) =
        X509Certificate::from_der(der).map_err(|e| TlsCheckError::X509(e.to_string()))?;
    let not_after = cert.validity().not_after.timestamp();
    Ok((not_after - now_unix).div_euclid(86_400))
}

pub async fn inspect_tls_cert(
    addr: SocketAddr,
    server_name: &str,
    timeout: Duration,
) -> Result<TlsCertInfo, TlsCheckError> {
    let mut roots = RootCertStore::empty();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    inspect_tls_cert_with_roots(addr, server_name, timeout, roots).await
}

pub async fn inspect_tls_cert_with_roots(
    addr: SocketAddr,
    server_name: &str,
    timeout: Duration,
    roots: RootCertStore,
) -> Result<TlsCertInfo, TlsCheckError> {
    let server_name = ServerName::try_from(server_name.to_string())
        .map_err(|_| TlsCheckError::InvalidServerName(server_name.to_string()))?;

    let provider = Arc::new(tokio_rustls::rustls::crypto::aws_lc_rs::default_provider());
    let config = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|e| TlsCheckError::X509(e.to_string()))?
        .with_root_certificates(roots)
        .with_no_client_auth();

    let connector = TlsConnector::from(Arc::new(config));
    let start = Instant::now();

    let tls_stream = tokio::time::timeout(timeout, async {
        let stream = TcpStream::connect(addr).await?;
        connector.connect(server_name, stream).await
    })
    .await
    .map_err(|_| TlsCheckError::Timeout)??;

    let tls_ms = u32::try_from(start.elapsed().as_millis()).unwrap_or(u32::MAX);

    let (_, conn) = tls_stream.get_ref();
    let certs = conn.peer_certificates().ok_or(TlsCheckError::NoPeerCert)?;
    let leaf = certs.first().ok_or(TlsCheckError::NoPeerCert)?;

    let now_unix = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let days_remaining = days_until_expiry(leaf.as_ref(), now_unix)?;

    Ok(TlsCertInfo {
        tls_ms,
        days_remaining,
    })
}
