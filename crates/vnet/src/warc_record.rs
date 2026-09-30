//! Builds and validates one WARC/1.1 `response` record from a verified capture.
//!
//! The record is deterministic: the same capture reference and staged bytes
//! always produce byte-identical output (record ID derived from the capture
//! ID, date from the fetch time), so a replay cannot mint a second record.
//!
//! The block is the HTTP response as recorded by vproxy: status line, the
//! recorded headers (already without `Transfer-Encoding`), a blank line, and
//! the exact staged bytes (transfer-decoded, content coding preserved).
//! After building, the record is parsed back with the `warc` crate and every
//! framing and digest field is re-checked before it may be committed.

use sha2::{Digest, Sha256};
use vcapture::capture::{CaptureRef, HeaderField};
use warc::{RecordType, WarcHeader, WarcReader};

use crate::error::VnetError;

pub struct BuiltRecord {
    pub bytes: Vec<u8>,
    pub record_id: String,
    pub sha256: String,
}

/// `<urn:uuid:…>` derived from the capture ID (UUIDv8 layout over BLAKE3).
pub fn record_id(capture_id: &str) -> String {
    let hash = blake3::hash(format!("vnet.warc-record.v1\0{capture_id}").as_bytes());
    let mut bytes = [0u8; 16];
    bytes.copy_from_slice(&hash.as_bytes()[..16]);
    format!("<urn:uuid:{}>", uuid::Uuid::new_v8(bytes))
}

/// RFC 4648 base32 with padding, the customary WARC digest encoding.
pub fn base32(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 32] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";
    let mut out = String::with_capacity(bytes.len().div_ceil(5) * 8);
    for chunk in bytes.chunks(5) {
        let mut buffer = [0u8; 5];
        buffer[..chunk.len()].copy_from_slice(chunk);
        let value = buffer
            .iter()
            .fold(0u64, |acc, b| (acc << 8) | u64::from(*b));
        let symbols = (chunk.len() * 8).div_ceil(5);
        for index in 0..8 {
            if index < symbols {
                out.push(ALPHABET[((value >> (35 - index * 5)) & 31) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

fn http_block(capture: &CaptureRef, body: &[u8]) -> Result<Vec<u8>, VnetError> {
    let reason = http::StatusCode::from_u16(capture.status)
        .ok()
        .and_then(|s| s.canonical_reason())
        .unwrap_or("");
    let mut block = Vec::with_capacity(body.len() + 1024);
    block.extend_from_slice(format!("HTTP/1.1 {} {reason}\r\n", capture.status).as_bytes());
    for HeaderField(name, value) in &capture.response_headers {
        let value = vcapture::latin1_encode(value)
            .map_err(|e| VnetError::InvalidMetadata(e.to_string()))?;
        block.extend_from_slice(name.as_bytes());
        block.extend_from_slice(b": ");
        block.extend_from_slice(&value);
        block.extend_from_slice(b"\r\n");
    }
    block.extend_from_slice(b"\r\n");
    block.extend_from_slice(body);
    Ok(block)
}

pub fn build_response_record(capture: &CaptureRef, body: &[u8]) -> Result<BuiltRecord, VnetError> {
    let payload_digest = Sha256::digest(body);
    if hex::encode(payload_digest) != capture.body.sha256 || body.len() as u64 != capture.body.size
    {
        return Err(VnetError::Corrupt(
            "staged bytes do not match the capture reference".into(),
        ));
    }
    let block = http_block(capture, body)?;
    let block_digest = Sha256::digest(&block);
    let record_id = record_id(&capture.capture_id);

    let mut headers = vec![
        ("WARC-Type", "response".to_owned()),
        ("WARC-Record-ID", record_id.clone()),
        (
            "WARC-Date",
            capture
                .fetched_at
                .to_rfc3339_opts(chrono::SecondsFormat::Micros, true),
        ),
        ("WARC-Target-URI", capture.effective_url.clone()),
    ];
    if let Some(ip) = &capture.remote_ip {
        headers.push(("WARC-IP-Address", ip.clone()));
    }
    headers.extend([
        (
            "WARC-Payload-Digest",
            format!("sha256:{}", base32(&payload_digest)),
        ),
        (
            "WARC-Block-Digest",
            format!("sha256:{}", base32(&block_digest)),
        ),
        (
            "Content-Type",
            "application/http;msgtype=response".to_owned(),
        ),
        ("Valle-Capture-Id", capture.capture_id.clone()),
        ("Content-Length", block.len().to_string()),
    ]);
    let mut bytes = Vec::with_capacity(block.len() + 1024);
    bytes.extend_from_slice(b"WARC/1.1\r\n");
    for (name, value) in headers {
        if value.bytes().any(|b| b.is_ascii_control()) {
            return Err(VnetError::InvalidMetadata(format!(
                "{name} contains control characters"
            )));
        }
        bytes.extend_from_slice(format!("{name}: {value}\r\n").as_bytes());
    }
    bytes.extend_from_slice(b"\r\n");
    bytes.extend_from_slice(&block);
    bytes.extend_from_slice(b"\r\n\r\n");

    validate_record(&bytes, capture, &record_id)?;
    Ok(BuiltRecord {
        sha256: hex::encode(Sha256::digest(&bytes)),
        bytes,
        record_id,
    })
}

/// Independent parse of the record bytes with the `warc` crate.
pub fn validate_record(
    bytes: &[u8],
    capture: &CaptureRef,
    record_id: &str,
) -> Result<(), VnetError> {
    let invalid = |reason: &str| VnetError::WarcAssembly(reason.to_owned());
    let mut records = WarcReader::new(bytes).iter_records();
    let record = records
        .next()
        .ok_or_else(|| invalid("no record parsed"))?
        .map_err(|e| VnetError::WarcAssembly(e.to_string()))?;
    if records.next().is_some() {
        return Err(invalid("trailing data after record"));
    }
    if record.warc_version() != "1.1" || *record.warc_type() != RecordType::Response {
        return Err(invalid("unexpected WARC version or type"));
    }
    if record.warc_id() != record_id {
        return Err(invalid("record ID mismatch"));
    }
    if record.header(WarcHeader::TargetURI).as_deref() != Some(capture.effective_url.as_str()) {
        return Err(invalid("target URI mismatch"));
    }
    let block = record.body();
    if block.len() as u64 != record.content_length() {
        return Err(invalid("content length mismatch"));
    }
    let expected_block = format!("sha256:{}", base32(&Sha256::digest(block)));
    if record.header(WarcHeader::BlockDigest).as_deref() != Some(expected_block.as_str()) {
        return Err(invalid("block digest mismatch"));
    }
    let separator = block
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .ok_or_else(|| invalid("HTTP block has no header terminator"))?;
    let payload = &block[separator + 4..];
    if hex::encode(Sha256::digest(payload)) != capture.body.sha256 {
        return Err(invalid("payload digest mismatch"));
    }
    let expected_payload = format!("sha256:{}", base32(&Sha256::digest(payload)));
    if record.header(WarcHeader::PayloadDigest).as_deref() != Some(expected_payload.as_str()) {
        return Err(invalid("payload digest header mismatch"));
    }
    Ok(())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use chrono::Utc;
    use vcapture::{
        capture::{RedirectHop, STAGING_STORE, StagedObject},
        instructions::TemplateRef,
        page::{PageMethod, capture_id},
    };

    pub fn capture(body: &[u8]) -> CaptureRef {
        let fetch_key = "f".repeat(64);
        let capture_id = capture_id(&fetch_key).unwrap();
        CaptureRef {
            schema_version: 1,
            body: StagedObject {
                store: STAGING_STORE.into(),
                key: format!("bodies/{capture_id}/attempt-1.body"),
                size: body.len() as u64,
                sha256: hex::encode(Sha256::digest(body)),
            },
            capture_id,
            job_id: format!("page-{fetch_key}-0"),
            fetch_key,
            attempt_id: "attempt-1".into(),
            namespace: "yzy".into(),
            target: "example-docs".into(),
            method: PageMethod::Get,
            user_agent_profile: "research".into(),
            capture_policy: "html-evidence".into(),
            template: TemplateRef::fetch_page(),
            requested_url: "https://docs.example.org/a".into(),
            effective_url: "https://docs.example.org/b".into(),
            redirects: vec![RedirectHop {
                url: "https://docs.example.org/a".into(),
                status: 301,
            }],
            fetched_at: Utc::now(),
            remote_ip: Some("93.184.216.34".into()),
            protocol: "HTTP/1.1".into(),
            status: 200,
            response_headers: vec![
                HeaderField("content-type".into(), "text/html".into()),
                HeaderField("content-length".into(), body.len().to_string()),
                HeaderField("x-latin1".into(), "caf\u{e9}".into()),
            ],
            redacted_headers: vec![],
            content_type: Some("text/html".into()),
            content_encoding: None,
            evidence_required: true,
        }
    }

    #[test]
    fn record_is_valid_deterministic_and_bound_to_bytes() {
        let body = b"<html>evidence</html>";
        let c = capture(body);
        let first = build_response_record(&c, body).unwrap();
        let second = build_response_record(&c, body).unwrap();
        assert_eq!(first.bytes, second.bytes, "replays are byte-identical");
        let text = String::from_utf8_lossy(&first.bytes);
        assert!(text.starts_with("WARC/1.1\r\nWARC-Type: response\r\n"));
        assert!(text.contains("HTTP/1.1 200 OK\r\ncontent-type: text/html\r\n"));
        assert!(
            first
                .bytes
                .windows(9)
                .any(|w| w == b"caf\xe9\r\n\r\n<" || w == b"x-latin1:")
        );
        assert!(build_response_record(&c, b"<html>tampered</html>").is_err());
        let mut other = c.clone();
        other.capture_id = vcapture::page::capture_id(&"e".repeat(64)).unwrap();
        assert_ne!(record_id(&other.capture_id), first.record_id);
    }

    #[test]
    fn base32_matches_rfc4648() {
        assert_eq!(base32(b""), "");
        assert_eq!(base32(b"f"), "MY======");
        assert_eq!(base32(b"foobar"), "MZXW6YTBOI======");
    }
}
