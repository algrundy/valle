use std::{net::IpAddr, path::PathBuf, time::Duration};

use anyhow::{Context, ensure};
use tonic::metadata::{Ascii, MetadataValue};

/// Operator-owned configuration, never supplied in model tool arguments.
/// v0 is a trusted-local subprocess, not a multi-user authenticated endpoint.
#[derive(Clone)]
pub struct Config {
    pub(crate) endpoint: String,
    pub(crate) space_id: String,
    pub(crate) workspace_name: Option<String>,
    pub(crate) token: Option<MetadataValue<Ascii>>,
    pub(crate) timeout: Duration,
    /// Operator-chosen file that receives one JSON line per query receipt.
    pub(crate) receipt_file: Option<PathBuf>,
}

impl Config {
    pub fn from_env() -> anyhow::Result<Self> {
        let endpoint =
            std::env::var("VALLE_MCP_VAPI_URL").unwrap_or_else(|_| "http://127.0.0.1:50051".into());
        let space = std::env::var("VALLE_MCP_SPACE_ID")
            .context("VALLE_MCP_SPACE_ID is required (for example, ch-robinson)")?;
        let mut config = Self::new(&endpoint, &space)?;
        config.workspace_name = std::env::var("VALLE_MCP_WORKSPACE_NAME").ok().filter(|name| {
            !name.trim().is_empty() && name.chars().count() <= 120 && !name.chars().any(char::is_control)
        });
        if let Some(path) = std::env::var_os("VALLE_MCP_RECEIPT_FILE") {
            let path = PathBuf::from(path);
            ensure!(path.is_absolute(), "VALLE_MCP_RECEIPT_FILE must be an absolute path");
            config.receipt_file = Some(path);
        }
        if let Ok(token) = std::env::var("VALLE_MCP_BEARER_TOKEN") {
            ensure!(
                !token.trim().is_empty(),
                "VALLE_MCP_BEARER_TOKEN cannot be empty"
            );
            let mut value = format!("Bearer {token}")
                .parse::<MetadataValue<Ascii>>()
                .map_err(|_| {
                    anyhow::anyhow!("VALLE_MCP_BEARER_TOKEN is not valid request metadata")
                })?;
            value.set_sensitive(true);
            config.token = Some(value);
        }
        Ok(config)
    }

    pub fn new(endpoint: &str, space_id: &str) -> anyhow::Result<Self> {
        let uri: http::Uri = endpoint.parse().context("Invalid VAPI endpoint")?;
        let host = uri.host().unwrap_or("").trim_matches(['[', ']']);
        let loopback = host == "localhost"
            || host
                .parse::<IpAddr>()
                .is_ok_and(|address| address.is_loopback());
        ensure!(
            uri.scheme_str() == Some("http")
                && loopback
                && uri
                    .authority()
                    .is_some_and(|authority| !authority.as_str().contains('@'))
                && uri.path_and_query().is_none_or(|part| part.as_str() == "/"),
            "v0 requires a loopback HTTP VAPI endpoint without credentials, path or query"
        );
        ensure!(
            !space_id.is_empty()
                && space_id.len() <= 120
                && space_id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b)),
            "Space ID must contain 1–120 ASCII letters, digits, dots, underscores or hyphens"
        );
        Ok(Self {
            endpoint: endpoint.into(),
            space_id: space_id.into(),
            workspace_name: None,
            token: None,
            timeout: Duration::from_secs(5),
            receipt_file: None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn confines_operator_configuration_to_trusted_local_vapi() {
        for url in [
            "http://127.0.0.1:50051",
            "http://[::1]:50051",
            "http://localhost:50051/",
        ] {
            assert!(Config::new(url, "test-space").is_ok(), "{url}");
        }
        for url in [
            "http://example.com:50051",
            "http://0.0.0.0:50051",
            "https://localhost:50051",
            "http://user@localhost:50051",
            "http://localhost:50051/path",
            "http://localhost:50051/?token=secret",
        ] {
            assert!(Config::new(url, "test-space").is_err(), "{url}");
        }
        assert!(Config::new("http://localhost:50051", "../other space").is_err());
        assert!(Config::new("http://localhost:50051", "").is_err());
    }
}
