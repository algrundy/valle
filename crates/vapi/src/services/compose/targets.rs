//! Resolves a pasted source URL against the configured target connections.
//!
//! The connection descriptor is public operator configuration: each sealed
//! origin's connection id, host, approved paths, archive policy, the public
//! URLs that redirect to it, and the non-secret binding template a target
//! symbol uses. Credentials stay in the sealed resource; nothing here fetches.

use serde::Deserialize;
use serde_json::{Map, Value, json};

use crate::proto::ResolveTargetUrlResponse;

pub const CONNECTIONS_ENV: &str = "VAPI_TARGET_CONNECTIONS_FILE";

#[derive(Debug, Deserialize)]
pub struct Connections {
    pub schema_version: u32,
    pub connections: Vec<Connection>,
}

#[derive(Debug, Deserialize)]
pub struct Connection {
    pub connection_id: String,
    pub scheme: String,
    pub host: String,
    #[serde(default)]
    pub port: Option<u16>,
    pub allowed_path_prefixes: Vec<String>,
    #[serde(default)]
    pub require_archive: bool,
    /// Public URLs that redirect to this origin: `prefix` is replaced by
    /// `path_prefix` to give the origin path.
    #[serde(default)]
    pub public_urls: Vec<PublicUrl>,
    /// Binding fields other than the connection, path, methods and archive.
    #[serde(default)]
    pub binding: Map<String, Value>,
}

#[derive(Debug, Deserialize)]
pub struct PublicUrl {
    pub prefix: String,
    pub path_prefix: String,
}

pub fn load(path: &str) -> Result<Connections, String> {
    let bytes = std::fs::read(path).map_err(|error| format!("read {path}: {error}"))?;
    let connections: Connections =
        serde_json::from_slice(&bytes).map_err(|error| format!("decode {path}: {error}"))?;
    if connections.schema_version != 1 {
        return Err(format!("{path}: unsupported schema_version {}", connections.schema_version));
    }
    Ok(connections)
}

fn outcome(status: &str, message: String) -> ResolveTargetUrlResponse {
    ResolveTargetUrlResponse { status: status.into(), message, ..Default::default() }
}

/// An exact approved path, or one under an approved prefix ending in "/".
fn admitted(allowed: &[String], path: &str) -> bool {
    allowed.iter().any(|entry| entry == path || (entry.ends_with('/') && path.starts_with(entry.as_str())))
}

fn clean_path(path: &str) -> bool {
    path.starts_with('/')
        && !path.contains("//")
        && !path.to_ascii_lowercase().contains("%2e")
        && !path.split('/').any(|segment| segment == "." || segment == "..")
}

pub fn resolve(connections: &Connections, raw: &str) -> ResolveTargetUrlResponse {
    let raw = raw.trim();
    let invalid = |why: &str| outcome("invalid_url", format!("{why} Paste a full http(s) URL to one file."));
    let Ok(uri) = raw.parse::<http::Uri>() else { return invalid("This is not a URL.") };
    let (Some(scheme), Some(authority)) = (uri.scheme_str(), uri.authority()) else {
        return invalid("The URL needs a scheme and host.");
    };
    if !matches!(scheme, "http" | "https") || authority.as_str().contains('@') {
        return invalid("Only plain http(s) URLs without credentials are supported.");
    }
    if uri.query().is_some() || raw.contains('#') {
        return invalid("Target paths are exact; remove the query string or fragment.");
    }
    let host = authority.host().to_ascii_lowercase();
    let default_port = if scheme == "https" { 443 } else { 80 };
    let port = authority.port_u16().unwrap_or(default_port);
    let path = uri.path().to_string();
    if !clean_path(&path) {
        return invalid("The path has empty, dot or encoded-dot segments.");
    }
    let public = format!("{scheme}://{host}{}{path}", if port == default_port { String::new() } else { format!(":{port}") });

    let matched = connections.connections.iter().find_map(|connection| {
        let origin_port = connection.port.unwrap_or(if connection.scheme == "https" { 443 } else { 80 });
        if connection.scheme == scheme && connection.host.eq_ignore_ascii_case(&host) && origin_port == port {
            return Some((connection, path.clone()));
        }
        connection.public_urls.iter().find_map(|alias| {
            public.strip_prefix(alias.prefix.as_str()).map(|rest| (connection, format!("{}{rest}", alias.path_prefix)))
        })
    });
    let Some((connection, origin_path)) = matched else {
        return outcome(
            "unknown_host",
            format!(
                "Valle has no target connection for {host}. An operator needs to add a sealed connection for this origin, with the paths it may fetch, before a pipeline can use it."
            ),
        );
    };
    let origin = format!("{}://{}", connection.scheme, connection.host);
    if !clean_path(&origin_path) || !admitted(&connection.allowed_path_prefixes, &origin_path) {
        return ResolveTargetUrlResponse {
            status: "blocked_path".into(),
            message: format!(
                "{host} is reachable through connection {}, but {origin_path} is not an approved path. An operator needs to add it to that connection's allowed paths.",
                connection.connection_id
            ),
            connection_id: connection.connection_id.clone(),
            origin,
            path: origin_path,
            allowed_paths: connection.allowed_path_prefixes.clone(),
            ..Default::default()
        };
    }
    let mut binding = connection.binding.clone();
    binding.insert("target_connection_id".into(), json!(connection.connection_id));
    binding.insert("allowed_paths".into(), json!([origin_path]));
    binding.insert("methods".into(), json!(["GET"]));
    binding.insert("require_archive".into(), json!(connection.require_archive));
    ResolveTargetUrlResponse {
        status: "supported".into(),
        message: format!(
            "Fetches {origin_path} from {origin} through connection {}.{}",
            connection.connection_id,
            if connection.require_archive { " Each fetch is archived before the pipeline uses it." } else { "" }
        ),
        connection_id: connection.connection_id.clone(),
        origin,
        path: origin_path,
        require_archive: connection.require_archive,
        binding: Some(crate::catalog::json_to_struct(&binding)),
        allowed_paths: connection.allowed_path_prefixes.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fec() -> Connections {
        serde_json::from_value(json!({
            "schema_version": 1,
            "connections": [{
                "connection_id": "fec-bulk-archive",
                "scheme": "https",
                "host": "cg-bucket.s3-us-gov-west-1.amazonaws.com",
                "allowed_path_prefixes": ["/bulk-downloads/1982/indiv82.zip"],
                "require_archive": true,
                "public_urls": [{ "prefix": "https://www.fec.gov/files/", "path_prefix": "/" }],
                "binding": { "store_id": "primary", "bucket": "valle-evidence", "input_prefix": "targets/jobs" }
            }]
        }))
        .unwrap()
    }

    #[test]
    fn a_public_url_resolves_to_the_origin_path_and_a_full_binding() {
        let got = resolve(&fec(), " https://www.fec.gov/files/bulk-downloads/1982/indiv82.zip ");
        assert_eq!(got.status, "supported", "{}", got.message);
        assert_eq!(got.connection_id, "fec-bulk-archive");
        assert_eq!(got.path, "/bulk-downloads/1982/indiv82.zip");
        assert!(got.require_archive);
        let binding = crate::catalog::struct_to_json(got.binding.as_ref().unwrap());
        assert_eq!(binding["allowed_paths"], json!(["/bulk-downloads/1982/indiv82.zip"]));
        assert_eq!(binding["target_connection_id"], json!("fec-bulk-archive"));
        assert_eq!(binding["bucket"], json!("valle-evidence"));
        let direct = resolve(&fec(), "https://CG-bucket.s3-us-gov-west-1.amazonaws.com/bulk-downloads/1982/indiv82.zip");
        assert_eq!((direct.status.as_str(), direct.path.as_str()), ("supported", "/bulk-downloads/1982/indiv82.zip"));
    }

    #[test]
    fn unknown_hosts_blocked_paths_and_unsafe_urls_explain_themselves() {
        let unknown = resolve(&fec(), "https://example.org/data.zip");
        assert_eq!(unknown.status, "unknown_host");
        assert!(unknown.binding.is_none());
        let blocked = resolve(&fec(), "https://www.fec.gov/files/bulk-downloads/1984/indiv84.zip");
        assert_eq!(blocked.status, "blocked_path");
        assert_eq!(blocked.allowed_paths, vec!["/bulk-downloads/1982/indiv82.zip"]);
        assert!(blocked.binding.is_none());
        for raw in [
            "not a url",
            "ftp://www.fec.gov/files/x.zip",
            "https://user@www.fec.gov/files/bulk-downloads/1982/indiv82.zip",
            "https://www.fec.gov/files/bulk-downloads/1982/indiv82.zip?x=1",
            "https://www.fec.gov/files/bulk-downloads/1982/../1982/indiv82.zip",
            "https://www.fec.gov:8443/files/bulk-downloads/1982/indiv82.zip",
        ] {
            let got = resolve(&fec(), raw);
            assert_ne!(got.status, "supported", "{raw}");
            assert!(got.binding.is_none(), "{raw}");
        }
    }
}
