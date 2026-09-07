//! Bearer-token authentication for publishers (`vactl`, and eventually
//! `sact`) that call the release endpoint.
//!
//! Tokens are never stored in plaintext. The config file holds a blake3
//! hash of each valid token; a presented token is hashed the same way and
//! compared in constant time. This bounds the damage of a leaked config
//! file (the operator still has to have captured a live request to recover
//! a usable token) and avoids timing side-channels on the comparison.

use subtle::ConstantTimeEq;

use crate::config::PublisherConfig;

pub struct PublisherTokens {
    entries: Vec<(String, [u8; 32])>,
}

impl PublisherTokens {
    pub fn load(publishers: &[PublisherConfig]) -> anyhow::Result<Self> {
        anyhow::ensure!(
            !publishers.is_empty(),
            "no publishers configured; every caller would be rejected"
        );
        let mut entries = Vec::with_capacity(publishers.len());
        let mut seen_ids = std::collections::BTreeSet::new();
        for publisher in publishers {
            anyhow::ensure!(!publisher.id.is_empty(), "publisher id cannot be empty");
            anyhow::ensure!(
                seen_ids.insert(publisher.id.clone()),
                "duplicate publisher id `{}`",
                publisher.id
            );
            let hash = parse_blake3_hex(&publisher.token_blake3).map_err(|error| {
                anyhow::anyhow!(
                    "publisher `{}` has an invalid token_blake3: {error}",
                    publisher.id
                )
            })?;
            entries.push((publisher.id.clone(), hash));
        }
        Ok(Self { entries })
    }

    /// Returns the matching publisher id, or `None` if no configured token
    /// matches. Every configured token is checked (no early return on the
    /// first mismatch) so total comparison time doesn't depend on where in
    /// the list a match would have been.
    pub fn authenticate(&self, presented_token: &str) -> Option<&str> {
        let presented_hash = blake3::hash(presented_token.trim().as_bytes());
        let presented_bytes = presented_hash.as_bytes();

        let mut matched: Option<&str> = None;
        for (publisher_id, expected_hash) in &self.entries {
            let is_match: bool = presented_bytes.ct_eq(expected_hash).into();
            if is_match {
                matched = Some(publisher_id.as_str());
            }
        }
        matched
    }
}

fn parse_blake3_hex(value: &str) -> anyhow::Result<[u8; 32]> {
    let bytes = hex_decode(value.trim())?;
    bytes
        .try_into()
        .map_err(|bytes: Vec<u8>| anyhow::anyhow!("expected 32 bytes, got {}", bytes.len()))
}

fn hex_decode(value: &str) -> anyhow::Result<Vec<u8>> {
    anyhow::ensure!(value.len() % 2 == 0, "hex string has odd length");
    (0..value.len())
        .step_by(2)
        .map(|index| {
            u8::from_str_radix(&value[index..index + 2], 16)
                .map_err(|error| anyhow::anyhow!("invalid hex digit: {error}"))
        })
        .collect()
}

/// Utility for operators: `vgate hash-token <token>` prints this so it can
/// be pasted into `vgate.toml` without the raw token ever touching disk.
pub fn hash_token_for_config(token: &str) -> String {
    blake3::hash(token.trim().as_bytes()).to_hex().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn publisher(id: &str, token: &str) -> PublisherConfig {
        PublisherConfig {
            id: id.to_owned(),
            token_blake3: hash_token_for_config(token),
        }
    }

    #[test]
    fn authenticates_a_known_token() {
        let tokens = PublisherTokens::load(&[publisher("vact-cli", "s3cret")]).unwrap();
        assert_eq!(tokens.authenticate("s3cret"), Some("vact-cli"));
        assert_eq!(tokens.authenticate("wrong"), None);
    }

    #[test]
    fn rejects_duplicate_publisher_ids() {
        let publishers = vec![publisher("vact-cli", "a"), publisher("vact-cli", "b")];
        assert!(PublisherTokens::load(&publishers).is_err());
    }

    #[test]
    fn rejects_empty_publisher_list() {
        assert!(PublisherTokens::load(&[]).is_err());
    }
}
