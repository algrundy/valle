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

#[derive(Default)]
pub struct CacheState {
    pub entries: HashMap<String, CacheEntry>,
    pub bytes: u64,
    pub clock: u64,
}

pub struct CacheEntry {
    pub path: PathBuf,
    pub size_bytes: u64,
    pub last_used: u64,
}
