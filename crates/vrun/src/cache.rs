use std::{
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

use proto::object::{ContentDigest, DigestAlgorithm, ObjectRef};
use sha2::{Digest as _, Sha256};
use tokio::{
    fs::{self, File, OpenOptions},
    io::{AsyncReadExt, AsyncWriteExt},
};

use crate::BlobStore;

static TEMP_SEQUENCE: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Clone)]
pub struct DiskArtifactCache {
    root: PathBuf,
    maximum_object_bytes: u64,
}

impl DiskArtifactCache {
    pub fn new(root: impl Into<PathBuf>, maximum_object_bytes: u64) -> anyhow::Result<Self> {
        anyhow::ensure!(
            maximum_object_bytes > 0,
            "maximum object size must be positive"
        );
        Ok(Self {
            root: root.into(),
            maximum_object_bytes,
        })
    }

    pub async fn materialize(
        &self,
        object: &ObjectRef,
        source: &dyn BlobStore,
    ) -> anyhow::Result<PathBuf> {
        anyhow::ensure!(
            object.size_bytes() <= self.maximum_object_bytes,
            "object exceeds the runner cache limit"
        );
        let final_path = self.path_for(object.digest());
        if fs::try_exists(&final_path).await? {
            if verify_file(&final_path, object).await.is_ok() {
                return Ok(final_path);
            }
            fs::remove_file(&final_path).await?;
        }
        let parent = final_path
            .parent()
            .ok_or_else(|| anyhow::anyhow!("cache path has no parent"))?;
        fs::create_dir_all(parent).await?;
        let sequence = TEMP_SEQUENCE.fetch_add(1, Ordering::Relaxed);
        let temporary = parent.join(format!(".{}.{}.partial", object.digest().hex(), sequence));
        let result = self.download(object, source, &temporary).await;
        if let Err(error) = result {
            let _ignored = fs::remove_file(&temporary).await;
            return Err(error);
        }
        fs::rename(&temporary, &final_path).await?;
        Ok(final_path)
    }

    pub async fn read_bounded(&self, path: &Path, maximum_bytes: u64) -> anyhow::Result<Vec<u8>> {
        let metadata = fs::metadata(path).await?;
        anyhow::ensure!(metadata.is_file(), "cached object is not a regular file");
        anyhow::ensure!(
            metadata.len() <= maximum_bytes,
            "cached object exceeds the read limit"
        );
        Ok(fs::read(path).await?)
    }

    fn path_for(&self, digest: &ContentDigest) -> PathBuf {
        let algorithm = match digest.algorithm() {
            DigestAlgorithm::Blake3 => "blake3",
            DigestAlgorithm::Sha256 => "sha256",
        };
        self.root
            .join(algorithm)
            .join(&digest.hex()[..2])
            .join(digest.hex())
    }

    async fn download(
        &self,
        object: &ObjectRef,
        source: &dyn BlobStore,
        temporary: &Path,
    ) -> anyhow::Result<()> {
        let mut stream = source.open(object).await?;
        let mut file = OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(temporary)
            .await?;
        let mut hasher = ObjectHasher::new(object.digest().algorithm());
        let mut written = 0u64;
        while let Some(chunk) = stream.recv().await {
            let chunk = chunk?;
            written = written
                .checked_add(u64::try_from(chunk.len())?)
                .ok_or_else(|| anyhow::anyhow!("object byte count overflow"))?;
            anyhow::ensure!(
                written <= object.size_bytes(),
                "object stream exceeded its declared size"
            );
            anyhow::ensure!(
                written <= self.maximum_object_bytes,
                "object stream exceeded the cache limit"
            );
            hasher.update(&chunk);
            file.write_all(&chunk).await?;
        }
        anyhow::ensure!(
            written == object.size_bytes(),
            "object stream ended before its declared size"
        );
        anyhow::ensure!(
            hasher.finish() == object.digest().hex(),
            "object digest mismatch"
        );
        file.sync_all().await?;
        Ok(())
    }
}

async fn verify_file(path: &Path, object: &ObjectRef) -> anyhow::Result<()> {
    let mut file = File::open(path).await?;
    let metadata = file.metadata().await?;
    anyhow::ensure!(metadata.is_file(), "cache entry is not a regular file");
    anyhow::ensure!(
        metadata.len() == object.size_bytes(),
        "cached object size mismatch"
    );
    let mut hasher = ObjectHasher::new(object.digest().algorithm());
    let mut buffer = vec![0u8; 64 * 1024];
    loop {
        let read = file.read(&mut buffer).await?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    anyhow::ensure!(
        hasher.finish() == object.digest().hex(),
        "cached object digest mismatch"
    );
    Ok(())
}

enum ObjectHasher {
    Blake3(Box<blake3::Hasher>),
    Sha256(Sha256),
}
impl ObjectHasher {
    fn new(algorithm: DigestAlgorithm) -> Self {
        match algorithm {
            DigestAlgorithm::Blake3 => Self::Blake3(Box::new(blake3::Hasher::new())),
            DigestAlgorithm::Sha256 => Self::Sha256(Sha256::new()),
        }
    }
    fn update(&mut self, bytes: &[u8]) {
        match self {
            Self::Blake3(value) => {
                value.update(bytes);
            }
            Self::Sha256(value) => {
                value.update(bytes);
            }
        }
    }
    fn finish(self) -> String {
        match self {
            Self::Blake3(value) => value.finalize().to_hex().to_string(),
            Self::Sha256(value) => format!("{:x}", value.finalize()),
        }
    }
}
