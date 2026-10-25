//! Page-fetch admission contract: what a producer may ask for, and the
//! admitted work vdupe hands to vproxy.
//!
//! A job selects operator-configured names (target alias, user-agent profile,
//! capture policy, instruction template) plus a relative path and an
//! observation key. It cannot name an origin, credential, header, broker
//! subject or script: those fields do not exist and unknown fields are denied.
use crate::instructions::TemplateRef;
use anyhow::{Context, Result, ensure};
use chrono::{DateTime, Utc};
use hmac::{Hmac, Mac};
use serde::{Deserialize, Serialize};
use sha2::Sha256;

pub const PAGE_JOB_SCHEMA_VERSION: u32 = 1;
pub const PAGE_WORK_SCHEMA_VERSION: u32 = 1;
pub const MAX_JOBS_PER_SUBMISSION: usize = 500;
pub const MAX_SUBMISSION_BYTES: usize = 1024 * 1024;
pub const MAX_PATH_BYTES: usize = 2048;
pub const MAX_OBSERVATION_KEY_BYTES: usize = 160;
/// NATS header carrying `v1=<hex HMAC-SHA256 of the exact payload bytes>`.
pub const SIGNATURE_HEADER: &str = "Vcapture-Signature";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum PageMethod {
    #[serde(rename = "GET")]
    Get,
    #[serde(rename = "HEAD")]
    Head,
}

impl PageMethod {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Get => "GET",
            Self::Head => "HEAD",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PageFetchJob {
    pub schema_version: u32,
    /// Operator-configured target alias; vproxy resolves it to an origin.
    pub target: String,
    pub method: PageMethod,
    /// Origin-relative path with optional query, e.g. `/filings?page=2`.
    pub path: String,
    pub user_agent_profile: String,
    pub capture_policy: String,
    /// Which scheduled observation this job belongs to, e.g.
    /// `edgar-current@2026-09-30T14:00:00Z`. Same key → same work (retries and
    /// duplicate submissions collapse); a later window → new work.
    pub observation_key: String,
    pub instruction: TemplateRef,
    /// Opaque producer correlation ID. Excluded from identity.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub producer_ref: Option<String>,
}

impl PageFetchJob {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.schema_version == PAGE_JOB_SCHEMA_VERSION,
            "unsupported page job schema {}",
            self.schema_version
        );
        crate::validate_token("target alias", &self.target, 64)?;
        crate::validate_token("user-agent profile", &self.user_agent_profile, 64)?;
        crate::validate_token("capture policy", &self.capture_policy, 64)?;
        validate_relative_path(&self.path)?;
        validate_observation_key(&self.observation_key)?;
        self.instruction.validate()?;
        if let Some(producer_ref) = &self.producer_ref {
            crate::validate_token("producer ref", producer_ref, 128)?;
        }
        Ok(())
    }
}

/// Origin-relative request target. Rejects anything that could change the
/// authority (`//host`, `scheme:`), smuggle requests (whitespace, controls,
/// backslashes), escape a configured path prefix (`..`, `%2e`, encoded `/`),
/// or carry a fragment. vproxy additionally checks the operator path prefixes.
pub fn validate_relative_path(path: &str) -> Result<()> {
    ensure!(
        !path.is_empty() && path.len() <= MAX_PATH_BYTES,
        "path must be 1..={MAX_PATH_BYTES} bytes"
    );
    ensure!(path.starts_with('/'), "path must start with `/`");
    ensure!(!path.starts_with("//"), "path cannot be scheme-relative");
    ensure!(
        path.bytes()
            .all(|b| b.is_ascii_graphic() && b != b'\\' && b != b'#'),
        "path must be visible ASCII without `\\` or `#`"
    );
    let (route, _query) = path.split_once('?').unwrap_or((path, ""));
    let bytes = path.as_bytes();
    for (index, byte) in bytes.iter().enumerate() {
        if *byte == b'%' {
            let hex = bytes
                .get(index + 1..index + 3)
                .context("truncated percent-encoding")?;
            ensure!(
                hex.iter().all(u8::is_ascii_hexdigit),
                "invalid percent-encoding in path"
            );
        }
    }
    let lowered = route.to_ascii_lowercase();
    ensure!(
        !lowered.contains("%2e") && !lowered.contains("%2f") && !lowered.contains("%5c"),
        "encoded dot or separator in path"
    );
    ensure!(
        route
            .split('/')
            .all(|segment| segment != ".." && segment != "."),
        "dot segments are not allowed in path"
    );
    Ok(())
}

pub fn validate_observation_key(key: &str) -> Result<()> {
    ensure!(
        !key.is_empty() && key.len() <= MAX_OBSERVATION_KEY_BYTES,
        "observation key must be 1..={MAX_OBSERVATION_KEY_BYTES} bytes"
    );
    ensure!(
        key.bytes().all(|b| b.is_ascii_alphanumeric()
            || matches!(b, b'.' | b'_' | b'-' | b':' | b'@' | b'/' | b'+')),
        "observation key contains an unsupported character"
    );
    Ok(())
}

/// What a producer publishes to vdupe's page input subject. The payload bytes
/// are authenticated with the producer's HMAC key via [`SIGNATURE_HEADER`].
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PageFetchSubmission {
    pub schema_version: u32,
    pub producer_id: String,
    pub jobs: Vec<PageFetchJob>,
}

impl PageFetchSubmission {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.schema_version == PAGE_JOB_SCHEMA_VERSION,
            "unsupported page submission schema"
        );
        crate::validate_token("producer id", &self.producer_id, 64)?;
        ensure!(
            !self.jobs.is_empty() && self.jobs.len() <= MAX_JOBS_PER_SUBMISSION,
            "submission must contain 1..={MAX_JOBS_PER_SUBMISSION} jobs"
        );
        for job in &self.jobs {
            job.validate()?;
        }
        Ok(())
    }
}

type HmacSha256 = Hmac<Sha256>;

/// Header value for a producer submission. Signs the exact bytes that will be
/// published, so no JSON canonicalisation is needed on either side.
pub fn sign_submission(key: &[u8], payload: &[u8]) -> Result<String> {
    ensure!(key.len() >= 32, "producer key must be at least 32 bytes");
    let mut mac = HmacSha256::new_from_slice(key)?;
    mac.update(payload);
    Ok(format!("v1={}", hex::encode(mac.finalize().into_bytes())))
}

/// Constant-time verification of [`sign_submission`].
pub fn verify_submission(key: &[u8], payload: &[u8], header: &str) -> Result<()> {
    let signature = header
        .strip_prefix("v1=")
        .context("unsupported signature version")?;
    let signature = hex::decode(signature).context("signature is not hex")?;
    let mut mac = HmacSha256::new_from_slice(key)?;
    mac.update(payload);
    mac.verify_slice(&signature)
        .map_err(|_| anyhow::anyhow!("signature mismatch"))
}

/// Stable capture identity for one admitted page fetch. Derived only from the
/// fetch key: retries, redeliveries and operator retry generations of the same
/// observation resolve to the same logical capture.
pub fn capture_id(fetch_key: &str) -> Result<String> {
    crate::validate_hex64("fetch key", fetch_key)?;
    let mut hasher = blake3::Hasher::new();
    hasher.update(b"vcapture.capture.v1\0");
    hasher.update(fetch_key.as_bytes());
    Ok(hasher.finalize().to_hex().to_string())
}

/// Admitted work published by vdupe on its page work subject. Carries identity
/// and the validated job; no response bodies and no secrets.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PageWork {
    pub schema_version: u32,
    pub namespace: String,
    pub fetch_key: String,
    pub capture_id: String,
    /// `page-<fetch_key>-<generation>`; also the NATS message ID.
    pub job_id: String,
    pub generation: i64,
    pub producer_id: String,
    pub evidence_required: bool,
    pub job: PageFetchJob,
    pub admitted_at: DateTime<Utc>,
}

impl PageWork {
    pub fn job_id_for(fetch_key: &str, generation: i64) -> String {
        format!("page-{fetch_key}-{generation}")
    }

    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.schema_version == PAGE_WORK_SCHEMA_VERSION,
            "unsupported page work schema {}",
            self.schema_version
        );
        crate::validate_token("namespace", &self.namespace, 128)?;
        crate::validate_hex64("fetch key", &self.fetch_key)?;
        ensure!(
            self.capture_id == capture_id(&self.fetch_key)?,
            "capture id does not belong to fetch key"
        );
        ensure!(self.generation >= 0, "negative generation");
        ensure!(
            self.job_id == Self::job_id_for(&self.fetch_key, self.generation),
            "job id does not match fetch key and generation"
        );
        crate::validate_token("producer id", &self.producer_id, 64)?;
        self.job.validate()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    pub(crate) fn job() -> PageFetchJob {
        serde_json::from_value(json!({
            "schema_version": 1,
            "target": "example-docs",
            "method": "GET",
            "path": "/filings/index.html?page=2",
            "user_agent_profile": "research",
            "capture_policy": "html-evidence",
            "observation_key": "docs-index@2026-09-30T14:00:00Z",
            "instruction": {"id": "fetch-page", "revision": 1}
        }))
        .unwrap()
    }

    #[test]
    fn job_cannot_carry_origin_credential_or_script() {
        job().validate().unwrap();
        for (field, value) in [
            ("url", json!("https://evil.example/")),
            ("origin", json!("https://evil.example")),
            ("headers", json!({"authorization": "Bearer x"})),
            ("credential", json!("prod-key")),
            ("subject", json!("vdupe.page.work")),
            ("script", json!("fetch('/')")),
        ] {
            let mut value_json = serde_json::to_value(job()).unwrap();
            value_json[field] = value;
            assert!(
                serde_json::from_value::<PageFetchJob>(value_json).is_err(),
                "{field} must be rejected"
            );
        }
        let mut value = serde_json::to_value(job()).unwrap();
        value["method"] = "POST".into();
        assert!(serde_json::from_value::<PageFetchJob>(value).is_err());
    }

    #[test]
    fn paths_cannot_escape_the_origin_or_prefix() {
        for path in [
            "https://evil.example/",
            "//evil.example/x",
            "relative",
            "/a/../b",
            "/a/%2e%2e/b",
            "/a%2fb",
            "/a\\b",
            "/a#frag",
            "/a b",
            "/a\r\nHost: x",
            "/bad%zz",
            "/trunc%2",
        ] {
            assert!(
                validate_relative_path(path).is_err(),
                "{path:?} must be rejected"
            );
        }
        for path in [
            "/",
            "/a/b.html",
            "/search?q=a%20b&page=2",
            "/x?next=/y/../z",
        ] {
            validate_relative_path(path).unwrap();
        }
    }

    #[test]
    fn signatures_authenticate_exact_bytes() {
        let key = [7u8; 32];
        let payload = br#"{"schema_version":1}"#;
        let header = sign_submission(&key, payload).unwrap();
        verify_submission(&key, payload, &header).unwrap();
        assert!(verify_submission(&key, b"{\"schema_version\":2}", &header).is_err());
        assert!(verify_submission(&[8u8; 32], payload, &header).is_err());
        assert!(verify_submission(&key, payload, "v2=00").is_err());
        assert!(sign_submission(&[1u8; 8], payload).is_err());
    }

    #[test]
    fn capture_id_is_stable_per_fetch_key() {
        let a = capture_id(&"a".repeat(64)).unwrap();
        assert_eq!(a, capture_id(&"a".repeat(64)).unwrap());
        assert_ne!(a, capture_id(&"b".repeat(64)).unwrap());
        assert!(capture_id("short").is_err());
    }

    #[test]
    fn work_identity_is_self_consistent() {
        let fetch_key = "c".repeat(64);
        let mut work = PageWork {
            schema_version: 1,
            namespace: "yzy".into(),
            fetch_key: fetch_key.clone(),
            capture_id: capture_id(&fetch_key).unwrap(),
            job_id: PageWork::job_id_for(&fetch_key, 0),
            generation: 0,
            producer_id: "deno-simple".into(),
            evidence_required: true,
            job: job(),
            admitted_at: Utc::now(),
        };
        work.validate().unwrap();
        work.generation = 1;
        assert!(work.validate().is_err());
    }
}
