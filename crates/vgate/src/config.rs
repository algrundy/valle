use std::{net::SocketAddr, path::PathBuf};

use serde::Deserialize;

#[derive(Debug, Deserialize)]
pub struct FileConfig {
    pub server: ServerConfig,
    #[serde(default)]
    pub publishers: Vec<PublisherConfig>,
    #[serde(default)]
    pub trusted_signing_keys: Vec<TrustedSigningKeyConfig>,
}

#[derive(Debug, Deserialize)]
pub struct ServerConfig {
    pub bind: SocketAddr,
    /// Serve plaintext HTTP instead of TLS. Refused unless `bind` is a
    /// loopback address, so this can't accidentally ship a plaintext
    /// listener on a public interface.
    #[serde(default)]
    pub allow_http: bool,
    pub tls_cert: Option<PathBuf>,
    pub tls_key: Option<PathBuf>,
    /// `sqlite://path/to/file.db` (relative paths are resolved from the
    /// working directory vgate is started in).
    pub database_url: String,
    #[serde(default = "default_max_body_bytes")]
    pub max_body_bytes: usize,
    #[serde(default = "default_request_timeout_seconds")]
    pub request_timeout_seconds: u64,
}

fn default_max_body_bytes() -> usize {
    1024 * 1024 // component *descriptors* are small JSON; the wasm itself never transits vgate
}

fn default_request_timeout_seconds() -> u64 {
    10
}

#[derive(Debug, Clone, Deserialize)]
pub struct PublisherConfig {
    pub id: String,
    /// blake3(token), hex-encoded. Generate with `vgate hash-token <token>`
    /// — never paste the raw token into this file.
    pub token_blake3: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct TrustedSigningKeyConfig {
    pub key_id: String,
    /// Base64-encoded 32-byte Ed25519 public key, matching the secret key
    /// `vactl` (or `sact`) signs releases with. Generate a pair with
    /// `vgate keygen`.
    pub public_key_base64: String,
}

impl FileConfig {
    pub async fn load(path: &std::path::Path) -> anyhow::Result<Self> {
        let raw = tokio::fs::read_to_string(path).await.map_err(|error| {
            anyhow::anyhow!("failed to read config file {}: {error}", path.display())
        })?;
        let config: FileConfig = toml::from_str(&raw)
            .map_err(|error| anyhow::anyhow!("failed to parse {}: {error}", path.display()))?;
        config.validate()?;
        Ok(config)
    }

    fn validate(&self) -> anyhow::Result<()> {
        let is_loopback = self.server.bind.ip().is_loopback();
        if self.server.allow_http {
            anyhow::ensure!(
                is_loopback,
                "server.allow_http is only permitted when server.bind is a loopback address \
                 (127.0.0.1/::1) — put a TLS-terminating reverse proxy in front for anything \
                 else, or configure server.tls_cert/server.tls_key"
            );
        } else {
            anyhow::ensure!(
                self.server.tls_cert.is_some() && self.server.tls_key.is_some(),
                "server.tls_cert and server.tls_key are required unless server.allow_http is \
                 set on a loopback bind"
            );
        }
        anyhow::ensure!(
            self.server.max_body_bytes > 0 && self.server.max_body_bytes <= 16 * 1024 * 1024,
            "server.max_body_bytes must be between 1 and 16MiB — release descriptors are small JSON"
        );
        anyhow::ensure!(
            (1..=300).contains(&self.server.request_timeout_seconds),
            "server.request_timeout_seconds must be between 1 and 300"
        );
        Ok(())
    }
}
