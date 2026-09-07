mod aux;
pub mod keyring;
mod proto;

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

use crate::adapters::cache::{
    aux::{cache_key, make_read_only, verify_bytes, verify_file},
    keyring::DescriptorKeyring,
    proto::{CacheEntry, CacheState},
};

static TEMP_SEQUENCE: AtomicU64 = AtomicU64::new(1);

pub struct CachedArtifactResolver {
    store: Arc<dyn ArtifactStore>,
    root: PathBuf,
    maximum_bytes: u64,
    state: Mutex<CacheState>,
    keyring: DescriptorKeyring,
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
