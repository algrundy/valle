use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};

use async_trait::async_trait;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use ed25519_dalek::{Signature, Verifier, VerifyingKey};
use sha2::{Digest as _, Sha256};
use tokio::sync::Mutex;
use valle_core::{
    artifacts::{ArtifactResolver, ArtifactStore, VerifiedArtifact},
    objects::{ContentDigest, DigestAlgorithm, ObjectRef, SignedObjectRef},
    releases::{
        COMPONENT_DESCRIPTOR_PAYLOAD_KIND, COMPONENT_DESCRIPTOR_SCHEMA_VERSION,
        descriptor_signature_payload,
    },
};

use crate::adapters::cache::aux::validate_key_id;

static TEMP_SEQUENCE: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Default)]
pub struct DescriptorKeyring {
    keys: HashMap<String, VerifyingKey>,
}

impl DescriptorKeyring {
    pub fn from_json(value: &str) -> anyhow::Result<Self> {
        let encoded: HashMap<String, String> = serde_json::from_str(value)?;
        anyhow::ensure!(!encoded.is_empty(), "descriptor keyring is empty");
        let mut keys = HashMap::with_capacity(encoded.len());
        for (id, value) in encoded {
            validate_key_id(&id)?;
            let bytes = STANDARD
                .decode(value.trim())
                .map_err(|error| anyhow::anyhow!("invalid descriptor key `{id}`: {error}"))?;
            let bytes: [u8; 32] = bytes.try_into().map_err(|bytes: Vec<u8>| {
                anyhow::anyhow!(
                    "descriptor key `{id}` is {} bytes; Ed25519 keys are 32 bytes",
                    bytes.len()
                )
            })?;
            let key = VerifyingKey::from_bytes(&bytes)?;
            anyhow::ensure!(
                keys.insert(id, key).is_none(),
                "duplicate descriptor key id"
            );
        }
        Ok(Self { keys })
    }

    pub fn verify(&self, reference: &SignedObjectRef) -> anyhow::Result<()> {
        reference.validate()?;
        anyhow::ensure!(
            reference.payload_kind == COMPONENT_DESCRIPTOR_PAYLOAD_KIND,
            "signed object is not a component descriptor"
        );
        anyhow::ensure!(
            reference.schema_version == COMPONENT_DESCRIPTOR_SCHEMA_VERSION,
            "unsupported component descriptor schema version"
        );
        let key = self.keys.get(&reference.signing_key_id).ok_or_else(|| {
            anyhow::anyhow!(
                "descriptor signing key `{}` is not trusted",
                reference.signing_key_id
            )
        })?;
        let signature = Signature::from_slice(&reference.signature)?;
        key.verify(&descriptor_signature_payload(reference)?, &signature)?;
        Ok(())
    }
}
