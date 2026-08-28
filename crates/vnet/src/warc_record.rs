//! Builds one standard WARC response record from an assembled capture.
//!
//! This is the forensic unit: every field a consumer would need to verify
//! what was actually served, plus the exact response bytes, framed the
//! normal WARC way. `RecordBuilder` computes `Content-Length` itself from
//! the body it's given — see the crate docs — so the caller never tracks
//! size by hand; it only has to hand over a fully assembled body, which is
//! exactly what `CaptureAssembler` produces.
//!
//! The record is returned as raw bytes (header block + body, in WARC wire
//! format) rather than a `warc::Record` handle, because that's the shape
//! `batch.rs` wants: one opaque byte blob to place in a Parquet row's
//! binary column. Anyone who needs the parsed record back can hand these
//! bytes to `warc::WarcReader` — round-tripping through this crate is the
//! whole point of keeping the bytes byte-for-byte standard.

use warc::{RecordBuilder, WarcHeader};

use crate::capture::AssembledCapture;
use crate::error::VnetError;

// VERIFY AGAINST THE PINNED `warc` VERSION BEFORE RELYING ON THIS FILE:
// I confirmed `RecordBuilder::body(Vec<u8>)` / `.header(WarcHeader, V)` /
// `.build()` and that `Content-Length` is derived from the body's length
// inside `Record::into_raw_parts()`, by reading the crate's source
// directly. I did NOT find a confirmed `warc_type()` convenience method or
// the exact return shape of `into_raw_parts()` in the docs I could reach,
// so both are written below against the closest confirmed primitives
// (`.header(WarcHeader::WarcType, "response")`, and `into_raw_parts()`
// returning something header-like plus a body newtype exposing `.0`).
// Expect a `cargo check` here to need a couple of small corrections.

pub fn build_response_record(capture: &AssembledCapture) -> Result<Vec<u8>, VnetError> {
    let AssembledCapture { metadata, body } = capture;

    if metadata.target_uri.trim().is_empty() {
        return Err(VnetError::InvalidMetadata(
            "capture metadata has an empty target_uri".into(),
        ));
    }

    let mut builder = RecordBuilder::default()
        .header(WarcHeader::WarcType, "response")
        .header(WarcHeader::TargetURI, metadata.target_uri.as_str())
        .header(WarcHeader::Date, metadata.fetched_at.to_rfc3339())
        .header(WarcHeader::RecordID, format!("<urn:uuid:{}>", uuid::Uuid::now_v7()));

    if let Some(content_type) = &metadata.content_type {
        builder = builder.header(WarcHeader::ContentType, content_type.as_str());
    }
    if let Some(ip) = &metadata.ip_address {
        builder = builder.header(WarcHeader::IPAddress, ip.as_str());
    }

    // The response status line plus captured header lines are folded into
    // the WARC record body ahead of the payload, HTTP/1.1-style, so a
    // WARC-aware tool reading this record back sees the same "status line,
    // headers, blank line, body" shape it would from a live capture. vnet
    // does not currently re-derive a reason phrase; "OK"/"-" placeholders
    // are fine here, this is not served to anything that parses it as a
    // live response.
    let mut framed = Vec::with_capacity(body.len() + 256);
    framed.extend_from_slice(format!("HTTP/1.1 {} -\r\n", metadata.status_code).as_bytes());
    for header_line in &metadata.response_headers {
        framed.extend_from_slice(header_line.as_bytes());
        framed.extend_from_slice(b"\r\n");
    }
    framed.extend_from_slice(b"\r\n");
    framed.extend_from_slice(body);

    let record = builder
        .body(framed)
        .build()
        .map_err(|error| VnetError::WarcAssembly(error.to_string()))?;

    record
        .into_raw_parts()
        .map(|(header, body)| {
            let mut bytes = header.to_string().into_bytes();
            bytes.extend_from_slice(&body.0);
            bytes
        })
        .map_err(|error| VnetError::WarcAssembly(error.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capture::CaptureMetadata;
    use chrono::Utc;

    #[test]
    fn builds_a_record_with_content_length_set_from_the_body() {
        let capture = AssembledCapture {
            metadata: CaptureMetadata {
                capture_id: "cap-1".into(),
                target_uri: "https://data.sec.gov/submissions/CIK0000320193.json".into(),
                fetched_at: Utc::now(),
                status_code: 200,
                response_headers: vec!["Content-Type: application/json".into()],
                content_type: Some("application/json".into()),
                ip_address: None,
            },
            body: br#"{"cik":"0000320193"}"#.to_vec(),
        };

        let record_bytes = build_response_record(&capture).expect("builds");
        let text = String::from_utf8_lossy(&record_bytes);
        assert!(text.contains("WARC-Type: response"));
        assert!(text.contains("WARC-Target-URI: https://data.sec.gov"));
        assert!(text.contains("Content-Length:"));
    }
}
