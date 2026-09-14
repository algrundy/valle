//! The sealed-resource envelope: the one wire contract Valled and Vworker
//! share about encrypted service credentials.
//!
//! ```text
//! Valled                                    Vworker (init container)
//!   ├─ gets plaintext from a secret broker
//!   ├─ frames it:  MAGIC ‖ len ‖ context ‖ resource JSON
//!   ├─ encrypts to the deployment's public key
//!   └─ SealedResourceEnvelope ──▶ plan ──▶ pod env
//!                                            ├─ validates the outer context
//!                                            ├─ decrypts with the mounted identity
//!                                            ├─ requires inner == outer context
//!                                            └─ writes /run/valle/resources/<id>.json
//! ```
//!
//! The context is deliberately carried **twice**: once in the clear, where the
//! control plane can route and audit on it, and once inside the ciphertext,
//! where only a holder of the private identity can see it. Requiring the two
//! to be identical is what stops a valid ciphertext from being replayed into
//! another deployment, world, runner, service, or resource slot — the outer
//! copy is the only half an attacker who cannot decrypt is able to edit.
//!
//! This module holds no key material and performs no encryption. Valled owns
//! sealing; Vworker's init container owns opening. Neither long-running
//! process holds the private identity.

use std::time::{SystemTime, UNIX_EPOCH};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::objects::ContentDigest;

const ENVELOPE_SCHEMA_VERSION: u32 = 1;
const MAXIMUM_CIPHERTEXT_BYTES: usize = 32 * 1024;

/// Marks the start of a decrypted payload. A decryption that succeeds but does
/// not begin with this is not a sealed resource, whatever else it may be.
pub const SEALED_PAYLOAD_MAGIC: &[u8] = b"VALLE-SEALED-RESOURCE\0";

/// Encryption format used for a sealed resource bundle.
///
/// This is deliberately an enum rather than an implied implementation so a
/// future KMS or OpenPGP backend can coexist with age without changing the
/// deployment-plan shape.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EnvelopeAlgorithm {
    AgeX25519,
}

/// Public context duplicated inside the encrypted payload. A future Vworker
/// decryptor must compare every field after decryption before using the
/// secret, preventing a valid ciphertext from being replayed into another
/// deployment, runner, service, or resource slot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EnvelopeContext {
    pub envelope_id: Uuid,
    pub deployment_id: Uuid,
    pub world_id: String,
    pub runner_id: String,
    pub service_id: String,
    pub resource_alias: String,
    pub resource_id: String,
    pub credential_version: u64,
    pub recipient_key_id: String,
    pub created_unix_ms: u64,
    pub expires_unix_ms: Option<u64>,
}

impl EnvelopeContext {
    pub fn validate(&self) -> anyhow::Result<()> {
        anyhow::ensure!(!self.envelope_id.is_nil(), "sealed envelope id is nil");
        anyhow::ensure!(
            !self.deployment_id.is_nil(),
            "sealed envelope deployment id is nil"
        );
        validate_identifier("sealed envelope world id", &self.world_id)?;
        validate_identifier("sealed envelope runner id", &self.runner_id)?;
        validate_identifier("sealed envelope service id", &self.service_id)?;
        validate_identifier("sealed envelope resource alias", &self.resource_alias)?;
        validate_identifier("sealed envelope resource id", &self.resource_id)?;
        validate_identifier("sealed envelope recipient key id", &self.recipient_key_id)?;
        anyhow::ensure!(
            self.credential_version > 0,
            "sealed envelope credential version must be positive"
        );
        anyhow::ensure!(
            self.created_unix_ms > 0,
            "sealed envelope creation time must be positive"
        );
        if let Some(expires) = self.expires_unix_ms {
            anyhow::ensure!(
                expires > self.created_unix_ms,
                "sealed envelope expiry must be after its creation time"
            );
        }
        Ok(())
    }
}

/// Ciphertext safe to persist in PostgreSQL/MinIO and expose to the runtime.
/// The corresponding private identity is never represented by this type.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SealedResourceEnvelope {
    pub schema_version: u32,
    pub algorithm: EnvelopeAlgorithm,
    pub context: EnvelopeContext,
    pub ciphertext_base64: String,
    pub ciphertext_blake3: String,
}

impl SealedResourceEnvelope {
    pub fn new(
        algorithm: EnvelopeAlgorithm,
        context: EnvelopeContext,
        ciphertext: &[u8],
    ) -> anyhow::Result<Self> {
        let envelope = Self {
            schema_version: ENVELOPE_SCHEMA_VERSION,
            algorithm,
            context,
            ciphertext_base64: STANDARD.encode(ciphertext),
            ciphertext_blake3: blake3::hash(ciphertext).to_hex().to_string(),
        };
        envelope.validate()?;
        Ok(envelope)
    }

    pub fn validate(&self) -> anyhow::Result<()> {
        anyhow::ensure!(
            self.schema_version == ENVELOPE_SCHEMA_VERSION,
            "unsupported sealed envelope schema version `{}`",
            self.schema_version
        );
        self.context.validate()?;
        let ciphertext = self.ciphertext()?;
        anyhow::ensure!(
            !ciphertext.is_empty(),
            "sealed envelope ciphertext is empty"
        );
        anyhow::ensure!(
            ciphertext.len() <= MAXIMUM_CIPHERTEXT_BYTES,
            "sealed envelope ciphertext is too large"
        );
        let declared = ContentDigest::blake3(self.ciphertext_blake3.clone())?;
        anyhow::ensure!(
            blake3::hash(&ciphertext).to_hex().as_str() == declared.hex(),
            "sealed envelope ciphertext digest does not match its bytes"
        );
        Ok(())
    }

    pub fn ciphertext(&self) -> anyhow::Result<Vec<u8>> {
        anyhow::ensure!(
            self.ciphertext_base64.len() <= MAXIMUM_CIPHERTEXT_BYTES * 4 / 3 + 8,
            "sealed envelope ciphertext encoding is too large"
        );
        STANDARD
            .decode(&self.ciphertext_base64)
            .map_err(|error| anyhow::anyhow!("sealed envelope ciphertext is not base64: {error}"))
    }
}

/// Frames a resource body with the context that must accompany it inside the
/// ciphertext.
///
/// Callers own the plaintext buffer's lifetime and zeroization; this only
/// decides the layout, so that the writer and the reader below cannot drift
/// apart.
pub fn seal_payload(context: &EnvelopeContext, body: &[u8]) -> anyhow::Result<Vec<u8>> {
    let encoded = serde_json::to_vec(context)?;
    let length = u32::try_from(encoded.len())?;
    let mut payload =
        Vec::with_capacity(SEALED_PAYLOAD_MAGIC.len() + 4 + encoded.len() + body.len());
    payload.extend_from_slice(SEALED_PAYLOAD_MAGIC);
    payload.extend_from_slice(&length.to_be_bytes());
    payload.extend_from_slice(&encoded);
    payload.extend_from_slice(body);
    Ok(payload)
}

/// Splits a decrypted payload back into its inner context and resource body.
///
/// The body is borrowed rather than copied so a caller holding a zeroizing
/// buffer keeps exactly one copy of the plaintext.
pub fn split_sealed_payload(payload: &[u8]) -> anyhow::Result<(EnvelopeContext, &[u8])> {
    let rest = payload
        .strip_prefix(SEALED_PAYLOAD_MAGIC)
        .ok_or_else(|| anyhow::anyhow!("decrypted payload is not a sealed Valle resource"))?;
    anyhow::ensure!(
        rest.len() >= 4,
        "sealed payload is truncated before its context length"
    );
    let (length, rest) = rest.split_at(4);
    let length = u32::from_be_bytes(length.try_into().expect("four bytes")) as usize;
    anyhow::ensure!(
        length > 0 && length <= rest.len(),
        "sealed payload declares a context length outside its own bytes"
    );
    let (encoded, body) = rest.split_at(length);
    let context: EnvelopeContext = serde_json::from_slice(encoded)
        .map_err(|error| anyhow::anyhow!("sealed payload context is not valid: {error}"))?;
    anyhow::ensure!(!body.is_empty(), "sealed payload carries no resource body");
    Ok((context, body))
}

fn validate_identifier(label: &str, value: &str) -> anyhow::Result<()> {
    anyhow::ensure!(!value.trim().is_empty(), "{label} is empty");
    anyhow::ensure!(value.len() <= 128, "{label} is too long");
    anyhow::ensure!(
        value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-' | b':')),
        "{label} contains an unsupported character"
    );
    Ok(())
}

/// Wall-clock milliseconds since the Unix epoch, shared by the sealing and
/// opening sides so an expiry means the same thing to both.
pub fn now_unix_ms() -> anyhow::Result<u64> {
    Ok(SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis() as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn context() -> EnvelopeContext {
        EnvelopeContext {
            envelope_id: Uuid::now_v7(),
            deployment_id: Uuid::now_v7(),
            world_id: "demo".into(),
            runner_id: "facts".into(),
            service_id: "facts".into(),
            resource_alias: "minio-primary".into(),
            resource_id: "minio-primary".into(),
            credential_version: 1,
            recipient_key_id: "service-key-v1".into(),
            created_unix_ms: 1,
            expires_unix_ms: None,
        }
    }

    #[test]
    fn a_framed_payload_round_trips_to_the_same_context_and_body() -> anyhow::Result<()> {
        let context = context();
        let payload = seal_payload(&context, br#"{"resource_id":"minio-primary"}"#)?;
        let (decoded, body) = split_sealed_payload(&payload)?;
        assert_eq!(decoded, context);
        assert_eq!(body, br#"{"resource_id":"minio-primary"}"#);
        Ok(())
    }

    #[test]
    fn a_payload_without_the_magic_is_not_a_sealed_resource() -> anyhow::Result<()> {
        let payload = seal_payload(&context(), b"{}")?;
        assert!(split_sealed_payload(&payload[1..]).is_err());
        assert!(split_sealed_payload(b"").is_err());
        Ok(())
    }

    #[test]
    fn a_declared_context_length_cannot_reach_past_the_payload() -> anyhow::Result<()> {
        let mut payload = seal_payload(&context(), b"{}")?;
        let offset = SEALED_PAYLOAD_MAGIC.len();
        payload[offset..offset + 4].copy_from_slice(&u32::MAX.to_be_bytes());
        assert!(split_sealed_payload(&payload).is_err());

        let mut payload = seal_payload(&context(), b"{}")?;
        payload[offset..offset + 4].copy_from_slice(&0_u32.to_be_bytes());
        assert!(split_sealed_payload(&payload).is_err());
        Ok(())
    }

    #[test]
    fn a_payload_with_a_context_but_no_body_is_refused() -> anyhow::Result<()> {
        let context = context();
        let encoded = serde_json::to_vec(&context)?;
        let mut payload = SEALED_PAYLOAD_MAGIC.to_vec();
        payload.extend_from_slice(&(encoded.len() as u32).to_be_bytes());
        payload.extend_from_slice(&encoded);
        assert!(split_sealed_payload(&payload).is_err());
        Ok(())
    }

    #[test]
    fn ciphertext_tampering_breaks_the_declared_digest() -> anyhow::Result<()> {
        let mut envelope =
            SealedResourceEnvelope::new(EnvelopeAlgorithm::AgeX25519, context(), b"ciphertext")?;
        envelope.validate()?;
        envelope.ciphertext_base64 = STANDARD.encode(b"changed");
        assert!(envelope.validate().is_err());
        Ok(())
    }

    #[test]
    fn an_envelope_expiry_must_follow_its_creation() {
        let mut context = context();
        context.expires_unix_ms = Some(context.created_unix_ms);
        assert!(context.validate().is_err());
    }
}
