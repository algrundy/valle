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
use serde::Serialize;
use sha2::{Digest as _, Sha256};
use tokio::sync::Mutex;
use virgil_core::{
    artifacts::{ArtifactResolver, ArtifactStore, VerifiedArtifact},
    objects::{ContentDigest, DigestAlgorithm, ObjectRef, SignedObjectRef},
};

static TEMP_SEQUENCE: AtomicU64 = AtomicU64::new(1);

/// Trusted descriptor signing keys, keyed by the exact id carried in a
/// `SignedObjectRef`. Unknown keys fail closed.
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

/// Canonical bytes signed for a descriptor reference. The signature binds the
/// payload kind, schema, immutable object identity, and digest—not a mutable
/// object-store URL.
pub fn descriptor_signature_payload(reference: &SignedObjectRef) -> anyhow::Result<Vec<u8>> {
    #[derive(Serialize)]
    struct Payload<'a> {
        payload_kind: &'a str,
        schema_version: u32,
        object: &'a ObjectRef,
        signing_key_id: &'a str,
    }

    Ok(serde_json::to_vec(&Payload {
        payload_kind: &reference.payload_kind,
        schema_version: reference.schema_version,
        object: &reference.object,
        signing_key_id: &reference.signing_key_id,
    })?)
}

/// Content-addressed, size-bounded disk cache. A cached file is verified once
/// per worker process, then its immutable digest path is reused without
/// downloading or hashing it again on every invocation.
pub struct CachedArtifactResolver {
    store: Arc<dyn ArtifactStore>,
    root: PathBuf,
    maximum_bytes: u64,
    state: Mutex<CacheState>,
    keyring: DescriptorKeyring,
}

#[derive(Default)]
struct CacheState {
    entries: HashMap<String, CacheEntry>,
    bytes: u64,
    clock: u64,
}

struct CacheEntry {
    path: PathBuf,
    size_bytes: u64,
    last_used: u64,
}

impl CachedArtifactResolver {
    pub async fn new(
        store: Arc<dyn ArtifactStore>,
        root: impl Into<PathBuf>,
        maximum_bytes: u64,
        keyring: DescriptorKeyring,
    ) -> anyhow::Result<Self> {
        anyhow::ensure!(maximum_bytes > 0, "artifact cache size must be positive");
        let root = root.into().join("artifacts");
        tokio::fs::create_dir_all(&root).await?;
        Ok(Self {
            store,
            root,
            maximum_bytes,
            state: Mutex::new(CacheState::default()),
            keyring,
        })
    }

    async fn resolve_object(&self, object: &ObjectRef) -> anyhow::Result<VerifiedArtifact> {
        anyhow::ensure!(
            object.size_bytes() <= self.maximum_bytes,
            "object is larger than the worker artifact cache"
        );
        let key = cache_key(object.digest());
        let path = self.root.join(&key);
        let mut state = self.state.lock().await;
        state.clock = state.clock.saturating_add(1);
        let now = state.clock;

        if let Some(entry) = state.entries.get_mut(&key) {
            entry.last_used = now;
            return Ok(VerifiedArtifact::from_verified_path(
                entry.path.clone(),
                object.digest().clone(),
                entry.size_bytes,
            ));
        }

        if tokio::fs::try_exists(&path).await? {
            match verify_file(&path, object).await {
                Ok(()) => {
                    self.make_room(&mut state, object.size_bytes(), Some(&key))
                        .await?;
                    state.bytes = state.bytes.saturating_add(object.size_bytes());
                    state.entries.insert(
                        key,
                        CacheEntry {
                            path: path.clone(),
                            size_bytes: object.size_bytes(),
                            last_used: now,
                        },
                    );
                    return Ok(VerifiedArtifact::from_verified_path(
                        path,
                        object.digest().clone(),
                        object.size_bytes(),
                    ));
                }
                Err(error) => {
                    tracing::warn!(path = %path.display(), %error, "discarding invalid cached artifact");
                    tokio::fs::remove_file(&path).await?;
                }
            }
        }

        let bytes = self.store.read(object).await?;
        verify_bytes(&bytes, object)?;
        self.make_room(&mut state, object.size_bytes(), None)
            .await?;

        let temporary = self.root.join(format!(
            ".{key}.{}.{}",
            std::process::id(),
            TEMP_SEQUENCE.fetch_add(1, Ordering::Relaxed)
        ));
        tokio::fs::write(&temporary, &bytes).await?;
        tokio::fs::rename(&temporary, &path).await?;
        make_read_only(&path).await?;

        state.bytes = state.bytes.saturating_add(object.size_bytes());
        state.entries.insert(
            key,
            CacheEntry {
                path: path.clone(),
                size_bytes: object.size_bytes(),
                last_used: now,
            },
        );
        Ok(VerifiedArtifact::from_verified_path(
            path,
            object.digest().clone(),
            object.size_bytes(),
        ))
    }

    async fn make_room(
        &self,
        state: &mut CacheState,
        incoming: u64,
        keep: Option<&str>,
    ) -> anyhow::Result<()> {
        while state.bytes.saturating_add(incoming) > self.maximum_bytes {
            let Some(key) = state
                .entries
                .iter()
                .filter(|(key, _)| keep != Some(key.as_str()))
                .min_by_key(|(_, entry)| entry.last_used)
                .map(|(key, _)| key.clone())
            else {
                anyhow::bail!("artifact cache cannot make room for object");
            };
            let entry = state.entries.remove(&key).expect("entry selected above");
            state.bytes = state.bytes.saturating_sub(entry.size_bytes);
            match tokio::fs::remove_file(&entry.path).await {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(error.into()),
            }
        }
        Ok(())
    }
}

#[async_trait]
impl ArtifactResolver for CachedArtifactResolver {
    async fn resolve(&self, object: &ObjectRef) -> anyhow::Result<VerifiedArtifact> {
        self.resolve_object(object).await
    }

    async fn resolve_signed(&self, object: &SignedObjectRef) -> anyhow::Result<VerifiedArtifact> {
        self.keyring.verify(object)?;
        self.resolve_object(&object.object).await
    }
}

fn cache_key(digest: &ContentDigest) -> String {
    let algorithm = match digest.algorithm() {
        DigestAlgorithm::Blake3 => "blake3",
        DigestAlgorithm::Sha256 => "sha256",
    };
    format!("{algorithm}-{}", digest.hex())
}

async fn verify_file(path: &Path, object: &ObjectRef) -> anyhow::Result<()> {
    let metadata = tokio::fs::metadata(path).await?;
    anyhow::ensure!(
        metadata.len() == object.size_bytes(),
        "cached object size mismatch"
    );
    let bytes = tokio::fs::read(path).await?;
    verify_bytes(&bytes, object)
}

fn verify_bytes(bytes: &[u8], object: &ObjectRef) -> anyhow::Result<()> {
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

async fn make_read_only(path: &Path) -> anyhow::Result<()> {
    let mut permissions = tokio::fs::metadata(path).await?.permissions();
    permissions.set_readonly(true);
    tokio::fs::set_permissions(path, permissions).await?;
    Ok(())
}

fn validate_key_id(value: &str) -> anyhow::Result<()> {
    anyhow::ensure!(!value.is_empty(), "descriptor key id is empty");
    anyhow::ensure!(
        value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-')),
        "descriptor key id contains an unsupported character"
    );
    Ok(())
}
