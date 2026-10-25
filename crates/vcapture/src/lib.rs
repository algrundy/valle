//! Wire contracts for the page-capture path: producer → vdupe → vproxy → vnet.
//!
//! Everything here is plain data plus validation; no IO. Each envelope carries
//! an explicit `schema_version` and denies unknown fields, so a producer cannot
//! smuggle an origin, credential, broker subject or script into a job.

pub mod capture;
pub mod instructions;
pub mod page;

use anyhow::{Result, ensure};

/// Lowercase 64-character hex (BLAKE3 or SHA-256 digests, fetch keys, capture IDs).
pub fn validate_hex64(label: &str, value: &str) -> Result<()> {
    ensure!(
        value.len() == 64
            && value
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)),
        "{label} must be 64 lowercase hex characters"
    );
    Ok(())
}

/// Operator/producer identifiers: aliases, profile and policy names, producer IDs.
pub fn validate_token(label: &str, value: &str, max: usize) -> Result<()> {
    ensure!(
        !value.is_empty() && value.len() <= max,
        "{label} must be 1..={max} bytes"
    );
    ensure!(
        value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-' | b':')),
        "{label} contains an unsupported character"
    );
    Ok(())
}

/// Header values are carried as ISO-8859-1-decoded bytes: every byte maps to
/// the char with the same code point, so arbitrary (even non-UTF-8) values
/// round-trip exactly into the WARC record.
pub fn latin1_decode(bytes: &[u8]) -> String {
    bytes.iter().map(|&b| b as char).collect()
}

pub fn latin1_encode(value: &str) -> Result<Vec<u8>> {
    value
        .chars()
        .map(|c| {
            u8::try_from(u32::from(c))
                .map_err(|_| anyhow::anyhow!("header value is not ISO-8859-1"))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn latin1_roundtrip_is_lossless() {
        let bytes: Vec<u8> = (0..=255).collect();
        assert_eq!(latin1_encode(&latin1_decode(&bytes)).unwrap(), bytes);
        assert!(latin1_encode("\u{263a}").is_err());
    }

    #[test]
    fn tokens_and_hex() {
        validate_token("alias", "sec-edgar.v1", 64).unwrap();
        assert!(validate_token("alias", "a/b", 64).is_err());
        assert!(validate_token("alias", "", 64).is_err());
        validate_hex64("key", &"a".repeat(64)).unwrap();
        assert!(validate_hex64("key", &"A".repeat(64)).is_err());
    }
}
