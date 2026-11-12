//! vproxy → vnet capture reference, vnet → (vdupe, others) receipt, and
//! vproxy → vdupe terminal failure.
//!
//! The capture reference is small: representation bytes live in an immutable
//! staged object that was fully committed before the reference was published.
//! `response_headers` and the staged bytes describe the same representation:
//! bytes are exactly the message body after transfer-decoding (content coding
//! such as gzip is preserved), and `Transfer-Encoding` is never recorded.
use anyhow::{Result, ensure};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

pub const CAPTURE_REF_SCHEMA_VERSION: u32 = 1;
pub const CAPTURE_RECEIPT_SCHEMA_VERSION: u32 = 1;
pub const FETCH_FAILURE_SCHEMA_VERSION: u32 = 1;
pub const MAX_RECORDED_HEADERS: usize = 200;
pub const MAX_RECORDED_HEADER_BYTES: usize = 64 * 1024;
pub const MAX_URL_BYTES: usize = 4096;
pub const MAX_REDIRECTS_RECORDED: usize = 32;
/// Logical store name for vproxy's staging area. vnet maps this to its own
/// configured store; an envelope can never point vnet at another bucket.
pub const STAGING_STORE: &str = "staging";
pub const STAGED_BODY_PREFIX: &str = "bodies/";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StagedObject {
    pub store: String,
    pub key: String,
    pub size: u64,
    /// SHA-256 of the staged bytes, lowercase hex.
    pub sha256: String,
}

impl StagedObject {
    pub fn validate(&self, capture_id: &str) -> Result<()> {
        ensure!(
            self.store == STAGING_STORE,
            "staged object must be in the staging store"
        );
        crate::validate_hex64("staged sha256", &self.sha256)?;
        let expected_prefix = format!("{STAGED_BODY_PREFIX}{capture_id}/");
        let rest = self
            .key
            .strip_prefix(&expected_prefix)
            .ok_or_else(|| anyhow::anyhow!("staged key is outside this capture's prefix"))?;
        ensure!(
            rest.ends_with(".body")
                && rest.len() <= 80
                && rest
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.')),
            "staged key has an unexpected shape"
        );
        Ok(())
    }
}

/// One header line as received (`name` lowercase), value ISO-8859-1 decoded.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HeaderField(pub String, pub String);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RedirectHop {
    pub url: String,
    pub status: u16,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CaptureRef {
    pub schema_version: u32,
    pub capture_id: String,
    pub fetch_key: String,
    pub job_id: String,
    /// Unique per execution attempt; the one whose manifest committed first wins.
    pub attempt_id: String,
    pub namespace: String,
    pub target: String,
    pub method: crate::page::PageMethod,
    pub user_agent_profile: String,
    pub capture_policy: String,
    pub template: crate::instructions::TemplateRef,
    pub requested_url: String,
    /// Final URL after permitted redirects, with no userinfo or fragment.
    pub effective_url: String,
    pub redirects: Vec<RedirectHop>,
    /// When the final response header arrived.
    pub fetched_at: DateTime<Utc>,
    pub remote_ip: Option<String>,
    /// Always `HTTP/1.1` in v1.
    pub protocol: String,
    pub status: u16,
    pub response_headers: Vec<HeaderField>,
    /// Lowercase names whose values were replaced by vproxy before recording.
    pub redacted_headers: Vec<String>,
    pub content_type: Option<String>,
    pub content_encoding: Option<String>,
    pub body: StagedObject,
    pub evidence_required: bool,
}

impl CaptureRef {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.schema_version == CAPTURE_REF_SCHEMA_VERSION,
            "unsupported capture reference schema {}",
            self.schema_version
        );
        crate::validate_hex64("capture id", &self.capture_id)?;
        crate::validate_hex64("fetch key", &self.fetch_key)?;
        ensure!(
            self.capture_id == crate::page::capture_id(&self.fetch_key)?,
            "capture id does not belong to fetch key"
        );
        ensure!(
            self.job_id
                .starts_with(&format!("page-{}-", self.fetch_key)),
            "job id does not belong to fetch key"
        );
        crate::validate_token("attempt id", &self.attempt_id, 64)?;
        crate::validate_token("namespace", &self.namespace, 128)?;
        crate::validate_token("target", &self.target, 64)?;
        crate::validate_token("user-agent profile", &self.user_agent_profile, 64)?;
        crate::validate_token("capture policy", &self.capture_policy, 64)?;
        self.template.validate()?;
        for url in [&self.requested_url, &self.effective_url] {
            validate_recorded_url(url)?;
        }
        ensure!(
            self.redirects.len() <= MAX_REDIRECTS_RECORDED,
            "too many redirects recorded"
        );
        for hop in &self.redirects {
            validate_recorded_url(&hop.url)?;
            ensure!((300..400).contains(&hop.status), "redirect hop must be 3xx");
        }
        ensure!(self.protocol == "HTTP/1.1", "unsupported protocol");
        ensure!((100..=599).contains(&self.status), "invalid status");
        ensure!(
            self.response_headers.len() <= MAX_RECORDED_HEADERS,
            "too many recorded headers"
        );
        let mut total = 0;
        for HeaderField(name, value) in &self.response_headers {
            ensure!(
                !name.is_empty()
                    && name
                        .bytes()
                        .all(|b| b.is_ascii_graphic() && b != b':' && !b.is_ascii_uppercase()),
                "invalid recorded header name"
            );
            ensure!(
                !value.chars().any(|c| matches!(c, '\r' | '\n' | '\0')),
                "invalid recorded header value"
            );
            ensure!(
                name != "transfer-encoding",
                "transfer-encoding must not be recorded"
            );
            total += name.len() + value.len() + 4;
        }
        ensure!(
            total <= MAX_RECORDED_HEADER_BYTES,
            "recorded headers too large"
        );
        self.body.validate(&self.capture_id)?;
        if self.method == crate::page::PageMethod::Head {
            ensure!(self.body.size == 0, "HEAD capture cannot have a body");
        }
        Ok(())
    }
}

fn validate_recorded_url(url: &str) -> Result<()> {
    ensure!(
        !url.is_empty() && url.len() <= MAX_URL_BYTES,
        "recorded URL length out of range"
    );
    ensure!(
        url.starts_with("https://") || url.starts_with("http://"),
        "recorded URL must be absolute http(s)"
    );
    ensure!(
        url.bytes().all(|b| b.is_ascii_graphic()),
        "recorded URL must be visible ASCII"
    );
    ensure!(!url.contains('#'), "recorded URL cannot carry a fragment");
    let authority = url
        .split_once("://")
        .map(|(_, rest)| rest)
        .unwrap_or_default();
    let authority = authority.split(['/', '?']).next().unwrap_or_default();
    ensure!(
        !authority.contains('@'),
        "recorded URL cannot carry userinfo"
    );
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ParquetLocation {
    pub store: String,
    pub key: String,
    pub row: u64,
}

/// Emitted by vnet only after the WARC record, its Parquet file and the
/// capture-ID index entry are all durably committed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CaptureReceipt {
    pub schema_version: u32,
    pub capture_id: String,
    pub fetch_key: String,
    /// The job/attempt whose staged bytes became the logical capture.
    pub job_id: String,
    pub attempt_id: String,
    pub namespace: String,
    pub warc_record_id: String,
    pub payload_sha256: String,
    pub payload_bytes: u64,
    pub warc_record_sha256: String,
    pub warc_record_bytes: u64,
    pub parquet: ParquetLocation,
    pub index_key: String,
    pub committed_at: DateTime<Utc>,
}

/// Capture-ID index entry committed by the archive writer after its Parquet file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IndexEntry {
    pub schema_version: u32,
    pub capture_id: String,
    pub fetch_key: String,
    pub job_id: String,
    pub attempt_id: String,
    pub namespace: String,
    pub payload_sha256: String,
    pub payload_bytes: u64,
    pub warc_record_id: String,
    pub warc_record_sha256: String,
    pub warc_record_bytes: u64,
    pub parquet: ParquetLocation,
    pub committed_at: DateTime<Utc>,
}

impl IndexEntry {
    pub fn same_bytes(&self, capture: &CaptureRef) -> bool {
        self.payload_sha256 == capture.body.sha256 && self.payload_bytes == capture.body.size
    }

    pub fn receipt(&self, index_key: &str) -> CaptureReceipt {
        CaptureReceipt {
            schema_version: CAPTURE_RECEIPT_SCHEMA_VERSION,
            capture_id: self.capture_id.clone(),
            fetch_key: self.fetch_key.clone(),
            job_id: self.job_id.clone(),
            attempt_id: self.attempt_id.clone(),
            namespace: self.namespace.clone(),
            warc_record_id: self.warc_record_id.clone(),
            payload_sha256: self.payload_sha256.clone(),
            payload_bytes: self.payload_bytes,
            warc_record_sha256: self.warc_record_sha256.clone(),
            warc_record_bytes: self.warc_record_bytes,
            parquet: self.parquet.clone(),
            index_key: index_key.to_owned(),
            committed_at: self.committed_at,
        }
    }
}

impl CaptureReceipt {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.schema_version == CAPTURE_RECEIPT_SCHEMA_VERSION,
            "unsupported receipt schema"
        );
        crate::validate_hex64("capture id", &self.capture_id)?;
        ensure!(
            self.capture_id == crate::page::capture_id(&self.fetch_key)?,
            "capture id does not belong to fetch key"
        );
        crate::validate_hex64("payload sha256", &self.payload_sha256)?;
        crate::validate_hex64("warc record sha256", &self.warc_record_sha256)?;
        crate::validate_token("namespace", &self.namespace, 128)?;
        Ok(())
    }
}

/// Why an admitted fetch will not produce evidence without operator action.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FailureCode {
    UnknownTarget,
    UnknownUserAgentProfile,
    UnknownCapturePolicy,
    UnsupportedInstruction,
    NotAuthorized,
    PathDenied,
    DestinationDenied,
    RedirectDenied,
    TooManyRedirects,
    StatusNotCaptured,
    ContentTypeDenied,
    ResponseTooLarge,
    Truncated,
    RetriesExhausted,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FetchFailure {
    pub schema_version: u32,
    pub fetch_key: String,
    pub capture_id: String,
    pub job_id: String,
    pub attempt_id: String,
    pub code: FailureCode,
    /// Short operator-facing explanation. Never contains secrets or bodies.
    pub detail: String,
    pub failed_at: DateTime<Utc>,
}

impl FetchFailure {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.schema_version == FETCH_FAILURE_SCHEMA_VERSION,
            "unsupported failure schema"
        );
        ensure!(
            self.capture_id == crate::page::capture_id(&self.fetch_key)?,
            "capture id does not belong to fetch key"
        );
        ensure!(self.detail.len() <= 512, "failure detail too long");
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{instructions::TemplateRef, page::PageMethod};

    pub(crate) fn capture() -> CaptureRef {
        let fetch_key = "d".repeat(64);
        let capture_id = crate::page::capture_id(&fetch_key).unwrap();
        CaptureRef {
            schema_version: 1,
            body: StagedObject {
                store: STAGING_STORE.into(),
                key: format!("bodies/{capture_id}/0192-attempt.body"),
                size: 5,
                sha256: "e".repeat(64),
            },
            capture_id,
            job_id: format!("page-{fetch_key}-0"),
            fetch_key,
            attempt_id: "0192-attempt".into(),
            namespace: "yzy".into(),
            target: "example-docs".into(),
            method: PageMethod::Get,
            user_agent_profile: "research".into(),
            capture_policy: "html-evidence".into(),
            template: TemplateRef::fetch_page(),
            requested_url: "https://docs.example/a".into(),
            effective_url: "https://docs.example/b".into(),
            redirects: vec![RedirectHop {
                url: "https://docs.example/a".into(),
                status: 301,
            }],
            fetched_at: Utc::now(),
            remote_ip: Some("93.184.216.34".into()),
            protocol: "HTTP/1.1".into(),
            status: 200,
            response_headers: vec![HeaderField("content-type".into(), "text/html".into())],
            redacted_headers: vec![],
            content_type: Some("text/html".into()),
            content_encoding: None,
            evidence_required: true,
        }
    }

    #[test]
    fn capture_reference_validation() {
        let valid = capture();
        valid.validate().unwrap();
        let roundtrip: CaptureRef =
            serde_json::from_slice(&serde_json::to_vec(&valid).unwrap()).unwrap();
        assert_eq!(roundtrip, valid);

        let mut bad = capture();
        bad.body.key = "bodies/other/x.body".into();
        assert!(bad.validate().is_err(), "foreign staged key");
        let mut bad = capture();
        bad.body.store = "evidence".into();
        assert!(bad.validate().is_err(), "foreign store");
        let mut bad = capture();
        bad.effective_url = "https://user:pw@docs.example/".into();
        assert!(bad.validate().is_err(), "userinfo");
        let mut bad = capture();
        bad.response_headers
            .push(HeaderField("transfer-encoding".into(), "chunked".into()));
        assert!(bad.validate().is_err(), "transfer-encoding");
        let mut bad = capture();
        bad.response_headers
            .push(HeaderField("x-injected".into(), "a\r\nb".into()));
        assert!(bad.validate().is_err(), "header injection");
        let mut bad = capture();
        bad.method = PageMethod::Head;
        assert!(bad.validate().is_err(), "HEAD body");
        let mut bad = serde_json::to_value(capture()).unwrap();
        bad["secret"] = "x".into();
        assert!(serde_json::from_value::<CaptureRef>(bad).is_err());
    }
}
