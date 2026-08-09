use std::{
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

use futures::TryStreamExt;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use crate::{
    ArtifactError, ArtifactPolicy, ArtifactReference, ArtifactSource, ContentDigest,
    VerifiedArtifact,
};

static TEMPORARY_SEQUENCE: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone)]
pub struct ArtifactCache {
    root: PathBuf,
}

impl ArtifactCache {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub async fn materialize(
        &self,
        source: &dyn ArtifactSource,
        policy: &ArtifactPolicy,
        reference: &ArtifactReference,
    ) -> Result<VerifiedArtifact, ArtifactError> {
        let final_path = self.final_path(&reference.digest);
        if tokio::fs::try_exists(&final_path)
            .await
            .map_err(|error| ArtifactError::filesystem(&final_path, error))?
        {
            verify_file(&final_path, reference, policy.maximum_size_bytes()).await?;
            return Ok(VerifiedArtifact::new(
                final_path,
                reference.digest.clone(),
                reference.size_bytes,
            ));
        }

        let parent = final_path
            .parent()
            .expect("digest cache path always has a parent");
        tokio::fs::create_dir_all(parent)
            .await
            .map_err(|error| ArtifactError::filesystem(parent, error))?;
        let temporary_path = temporary_path(&final_path);
        let result = self
            .download(source, policy, reference, &temporary_path, &final_path)
            .await;
        if result.is_err() {
            let _ = tokio::fs::remove_file(&temporary_path).await;
        }
        result
    }

    async fn download(
        &self,
        source: &dyn ArtifactSource,
        policy: &ArtifactPolicy,
        reference: &ArtifactReference,
        temporary_path: &Path,
        final_path: &Path,
    ) -> Result<VerifiedArtifact, ArtifactError> {
        let mut stream = source.stream(reference).await?;
        let mut file = tokio::fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(temporary_path)
            .await
            .map_err(|error| ArtifactError::filesystem(temporary_path, error))?;
        let mut hasher = blake3::Hasher::new();
        let mut received = 0_u64;

        while let Some(chunk) = stream.try_next().await? {
            received = received
                .checked_add(
                    u64::try_from(chunk.len()).map_err(|_| ArtifactError::TooLarge {
                        maximum_bytes: policy.maximum_size_bytes(),
                    })?,
                )
                .ok_or(ArtifactError::TooLarge {
                    maximum_bytes: policy.maximum_size_bytes(),
                })?;
            if received > policy.maximum_size_bytes() || received > reference.size_bytes {
                return Err(ArtifactError::TooLarge {
                    maximum_bytes: policy.maximum_size_bytes().min(reference.size_bytes),
                });
            }
            hasher.update(&chunk);
            file.write_all(&chunk)
                .await
                .map_err(|error| ArtifactError::filesystem(temporary_path, error))?;
        }
        file.sync_all()
            .await
            .map_err(|error| ArtifactError::filesystem(temporary_path, error))?;
        validate_observed(reference, received, &hasher.finalize().to_hex())?;
        tokio::fs::rename(temporary_path, final_path)
            .await
            .map_err(|error| ArtifactError::filesystem(final_path, error))?;
        Ok(VerifiedArtifact::new(
            final_path.to_owned(),
            reference.digest.clone(),
            received,
        ))
    }

    fn final_path(&self, digest: &ContentDigest) -> PathBuf {
        self.root
            .join(&digest.algorithm)
            .join(format!("{}.wasm", digest.value))
    }
}

async fn verify_file(
    path: &Path,
    reference: &ArtifactReference,
    maximum_size_bytes: u64,
) -> Result<(), ArtifactError> {
    let mut file = tokio::fs::File::open(path)
        .await
        .map_err(|error| ArtifactError::filesystem(path, error))?;
    let mut buffer = vec![0_u8; 64 * 1024];
    let mut hasher = blake3::Hasher::new();
    let mut received = 0_u64;
    loop {
        let count = file
            .read(&mut buffer)
            .await
            .map_err(|error| ArtifactError::filesystem(path, error))?;
        if count == 0 {
            break;
        }
        received = received
            .checked_add(u64::try_from(count).map_err(|_| ArtifactError::TooLarge {
                maximum_bytes: maximum_size_bytes,
            })?)
            .ok_or(ArtifactError::TooLarge {
                maximum_bytes: maximum_size_bytes,
            })?;
        if received > maximum_size_bytes {
            return Err(ArtifactError::TooLarge {
                maximum_bytes: maximum_size_bytes,
            });
        }
        hasher.update(&buffer[..count]);
    }
    validate_observed(reference, received, &hasher.finalize().to_hex())
}

fn validate_observed(
    reference: &ArtifactReference,
    received: u64,
    observed_digest: &str,
) -> Result<(), ArtifactError> {
    if received != reference.size_bytes {
        return Err(ArtifactError::SizeMismatch {
            expected: reference.size_bytes,
            actual: received,
        });
    }
    if observed_digest != reference.digest.value {
        return Err(ArtifactError::DigestMismatch {
            expected: reference.digest.value.clone(),
            actual: observed_digest.to_owned(),
        });
    }
    Ok(())
}

fn temporary_path(final_path: &Path) -> PathBuf {
    let sequence = TEMPORARY_SEQUENCE.fetch_add(1, Ordering::Relaxed);
    final_path.with_extension(format!("{}.{}.part", std::process::id(), sequence))
}
