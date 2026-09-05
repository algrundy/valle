use std::path::Path;

use axum_server::tls_rustls::RustlsConfig;

/// Loads a PEM certificate chain and private key for native TLS.
///
/// For anything internet-facing, seriously consider putting a
/// TLS-terminating reverse proxy (Caddy is the least-effort option — it
/// gets you automatic Let's Encrypt renewal for free) in front of vgate
/// instead, with vgate bound to loopback and `server.allow_http = true`.
/// This path exists for standalone deployments and local development where
/// standing up a proxy is more machinery than the pilot needs yet.
pub async fn load(cert_path: &Path, key_path: &Path) -> anyhow::Result<RustlsConfig> {
    RustlsConfig::from_pem_file(cert_path, key_path)
        .await
        .map_err(|error| {
            anyhow::anyhow!(
                "failed to load TLS cert/key ({}, {}): {error}",
                cert_path.display(),
                key_path.display()
            )
        })
}
