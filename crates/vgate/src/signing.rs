//! Ed25519 verification of incoming `ComponentRelease` documents.
//!
//! This is the actual supply-chain gate: everything downstream (vworkers
//! pulling components to execute) trusts that whatever is registered here
//! was produced by a holder of one of these private keys. Bearer-token
//! auth (`auth.rs`) only says "a configured publisher sent this request" —
//! it says nothing about whether the *release itself* is authentic. A
//! stolen or misrouted bearer token must not be enough to register a
//! malicious component; the signature check is what stops that.

use base64::{Engine as _, engine::general_purpose::STANDARD};
use ed25519_dalek::{Signature, Verifier, VerifyingKey};
use valle_core::releases::{ComponentRelease, descriptor_signature_payload};

use crate::config::TrustedSigningKeyConfig;

pub struct TrustedSigningKeys {
    keys: std::collections::HashMap<String, VerifyingKey>,
}

impl TrustedSigningKeys {
    pub fn load(entries: &[TrustedSigningKeyConfig]) -> anyhow::Result<Self> {
        anyhow::ensure!(
            !entries.is_empty(),
            "no trusted signing keys configured; every release would be rejected"
        );
        let mut keys = std::collections::HashMap::with_capacity(entries.len());
        for entry in entries {
            anyhow::ensure!(!entry.key_id.is_empty(), "signing key id cannot be empty");
            let bytes = STANDARD
                .decode(entry.public_key_base64.trim())
                .map_err(|error| {
                    anyhow::anyhow!(
                        "signing key `{}` is not valid base64: {error}",
                        entry.key_id
                    )
                })?;
            let bytes: [u8; 32] = bytes.try_into().map_err(|bytes: Vec<u8>| {
                anyhow::anyhow!(
                    "signing key `{}` is {} bytes; Ed25519 public keys are 32 bytes",
                    entry.key_id,
                    bytes.len()
                )
            })?;
            let verifying_key = VerifyingKey::from_bytes(&bytes).map_err(|error| {
                anyhow::anyhow!(
                    "signing key `{}` is not a valid Ed25519 point: {error}",
                    entry.key_id
                )
            })?;
            anyhow::ensure!(
                keys.insert(entry.key_id.clone(), verifying_key).is_none(),
                "duplicate signing key id `{}`",
                entry.key_id
            );
        }
        Ok(Self { keys })
    }
}

#[derive(Debug)]
pub enum VerificationError {
    UntrustedSigner,
    MalformedSignature,
    SignatureMismatch,
    RecomputePayloadFailed(anyhow::Error),
}

/// Recomputes the exact bytes `vactl` signed (via valle-core's own
/// `descriptor_signature_payload`, the same helper `ReleaseSigner` uses)
/// and verifies them against the release's claimed signature and signer.
pub fn verify_release(
    release: &ComponentRelease,
    trusted_keys: &TrustedSigningKeys,
) -> Result<(), VerificationError> {
    let signing_key_id = &release.descriptor_ref.signing_key_id;
    let verifying_key = trusted_keys
        .keys
        .get(signing_key_id)
        .ok_or(VerificationError::UntrustedSigner)?;

    let signature_bytes: &[u8] = &release.descriptor_ref.signature;
    let signature_bytes: [u8; 64] = signature_bytes
        .try_into()
        .map_err(|_| VerificationError::MalformedSignature)?;
    let signature = Signature::from_bytes(&signature_bytes);

    let payload = descriptor_signature_payload(&release.descriptor_ref)
        .map_err(VerificationError::RecomputePayloadFailed)?;

    verifying_key
        .verify(&payload, &signature)
        .map_err(|_| VerificationError::SignatureMismatch)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_empty_keyring() {
        assert!(TrustedSigningKeys::load(&[]).is_err());
    }

    #[test]
    fn rejects_malformed_base64() {
        let entries = [TrustedSigningKeyConfig {
            key_id: "development".to_owned(),
            public_key_base64: "not base64 at all !!".to_owned(),
        }];
        assert!(TrustedSigningKeys::load(&entries).is_err());
    }

    #[test]
    fn rejects_wrong_length_keys() {
        let entries = [TrustedSigningKeyConfig {
            key_id: "development".to_owned(),
            public_key_base64: STANDARD.encode(b"too short"),
        }];
        assert!(TrustedSigningKeys::load(&entries).is_err());
    }

    #[test]
    fn rejects_duplicate_key_ids() {
        let key = ed25519_dalek::SigningKey::from_bytes(&[7u8; 32]).verifying_key();
        let encoded = STANDARD.encode(key.to_bytes());
        let entries = [
            TrustedSigningKeyConfig {
                key_id: "development".to_owned(),
                public_key_base64: encoded.clone(),
            },
            TrustedSigningKeyConfig {
                key_id: "development".to_owned(),
                public_key_base64: encoded,
            },
        ];
        assert!(TrustedSigningKeys::load(&entries).is_err());
    }
}
