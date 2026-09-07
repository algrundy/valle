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

static TEMP_SEQUENCE: AtomicU64 = AtomicU64::new(1);

pub fn cache_key(digest: &ContentDigest) -> String {
    let algorithm = match digest.algorithm() {
        DigestAlgorithm::Blake3 => "blake3",
        DigestAlgorithm::Sha256 => "sha256",
    };
    format!("{algorithm}-{}", digest.hex())
}

pub async fn verify_file(path: &Path, object: &ObjectRef) -> anyhow::Result<()> {
    let metadata = tokio::fs::metadata(path).await?;
    anyhow::ensure!(
        metadata.len() == object.size_bytes(),
        "cached object size mismatch"
    );
    let bytes = tokio::fs::read(path).await?;
    verify_bytes(&bytes, object)
}

pub fn verify_bytes(bytes: &[u8], object: &ObjectRef) -> anyhow::Result<()> {
    anyhow::ensure!(
        bytes.len() as u64 == object.size_bytes(),
        "object size does not match reference"
    );
    let actual = match object.digest().algorithm() {
        DigestAlgorithm::Blake3 => blake3::hash(bytes).to_hex().to_string(),
        DigestAlgorithm::Sha256 => format!("{:x}", Sha256::digest(bytes)),
    };
    anyhow::ensure!(actual == object.digest().hex(), "object digest mismatch");
    Ok(())
}

pub async fn make_read_only(path: &Path) -> anyhow::Result<()> {
    let mut permissions = tokio::fs::metadata(path).await?.permissions();
    permissions.set_readonly(true);
    tokio::fs::set_permissions(path, permissions).await?;
    Ok(())
}

pub fn validate_key_id(value: &str) -> anyhow::Result<()> {
    anyhow::ensure!(!value.is_empty(), "descriptor key id is empty");
    anyhow::ensure!(
        value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-')),
        "descriptor key id contains an unsupported character"
    );
    Ok(())
}
