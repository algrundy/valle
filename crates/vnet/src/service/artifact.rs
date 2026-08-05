use std::collections::HashMap;
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{anyhow, Context, Result};
use chrono::Utc;
use dashmap::DashMap;
use sha2::{Digest, Sha256};
use tokio::task;
use tracing::{info, warn};
use uuid::Uuid;

use crate::uploader::{ObjectStorageUploader, UploadReceipt};

#[derive(Debug, Clone)]
pub struct ArtifactIngestConfig {
    /// Local scratch directory for in-progress artifact uploads.
    pub work_dir: PathBuf,

    /// Destination object storage bucket.
    pub bucket: String,

    /// Destination object key prefix, e.g. "sources" or "artifacts/raw".
    pub prefix: String,
}

#[derive(Debug, Clone)]
pub struct ArtifactStart {
    pub source_id: String,
    pub artifact_kind: String,
    pub filename: String,
    pub content_type: String,
    pub config_hash: Option<String>,
}

#[derive(Debug, Clone)]
pub struct ArtifactUploadHandle {
    pub upload_id: String,
}

#[derive(Debug, Clone)]
pub struct ArtifactCompleted {
    pub upload_id: String,
    pub source_id: String,
    pub artifact_kind: String,

    pub bucket: String,
    pub object_key: String,

    pub size_bytes: u64,
    pub sha256: String,
    pub content_type: String,
    pub config_hash: Option<String>,
    pub completed_at: String,

    pub upload_receipt: UploadReceipt,
}

#[derive(Debug)]
struct ArtifactUploadState {
    upload_id: String,
    source_id: String,
    artifact_kind: String,
    filename: String,
    content_type: String,
    config_hash: Option<String>,
    temp_path: PathBuf,
    size_bytes: u64,
    hasher: Sha256,
    file: File,
    closed: bool,
}

#[derive(Debug, Clone)]
pub struct ArtifactIngestService {
    cfg: ArtifactIngestConfig,
    uploader: ObjectStorageUploader,
    uploads: Arc<DashMap<String, ArtifactUploadState>>,
}

impl ArtifactIngestService {
    pub fn new(cfg: ArtifactIngestConfig, uploader: ObjectStorageUploader) -> Result<Self> {
        fs::create_dir_all(&cfg.work_dir)
            .with_context(|| format!("create artifact work dir {}", cfg.work_dir.display()))?;

        Ok(Self {
            cfg,
            uploader,
            uploads: Arc::new(DashMap::new()),
        })
    }

    /// Recover completed-looking temp files from a previous crash by uploading them.
    ///
    /// This is intentionally conservative. It only uploads files with the `.artifact.part`
    /// suffix. In-progress state metadata is not recovered yet; unknown values are stamped.
    pub async fn recover_orphaned_artifacts(&self) -> Result<Vec<ArtifactCompleted>> {
        let mut recovered = Vec::new();

        for entry in fs::read_dir(&self.cfg.work_dir)
            .with_context(|| format!("scan artifact work dir {}", self.cfg.work_dir.display()))?
        {
            let entry = entry?;
            let path = entry.path();
            if !is_artifact_temp(&path) {
                continue;
            }

            let filename = path
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("recovered.artifact.part")
                .to_string();

            let source_id = "recovered".to_string();
            let artifact_kind = "unknown".to_string();
            let content_type = "application/octet-stream".to_string();
            let upload_id = Uuid::new_v4().to_string();
            let object_key = self.object_key_for(&source_id, &artifact_kind, &filename);
            let completed = self
                .upload_path_and_delete(
                    upload_id,
                    source_id,
                    artifact_kind,
                    object_key,
                    path,
                    content_type,
                    
                    None,
                )
                .await?;

            warn!(object_key=%completed.object_key, bytes=completed.size_bytes, "recovered orphaned artifact");
            recovered.push(completed);
        }

        Ok(recovered)
    }

    pub fn start(&self, start: ArtifactStart) -> Result<ArtifactUploadHandle> {
        let upload_id = Uuid::new_v4().to_string();
        let safe_filename = safe_name(&start.filename);
        let temp_name = format!("{}-{}.artifact.part", upload_id, safe_filename);
        let temp_path = self.cfg.work_dir.join(temp_name);

        let file = OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&temp_path)
            .with_context(|| format!("create artifact temp {}", temp_path.display()))?;

        let state = ArtifactUploadState {
            upload_id: upload_id.clone(),
            source_id: start.source_id,
            artifact_kind: start.artifact_kind,
            filename: start.filename,
            content_type: start.content_type,
            config_hash: start.config_hash,
            temp_path,
            size_bytes: 0,
            hasher: Sha256::new(),
            file,
            closed: false,
        };

        self.uploads.insert(upload_id.clone(), state);
        Ok(ArtifactUploadHandle { upload_id })
    }

    pub fn write_chunk(&self, upload_id: &str, bytes: &[u8]) -> Result<u64> {
        if bytes.is_empty() {
            return Ok(0);
        }

        let mut state = self
            .uploads
            .get_mut(upload_id)
            .ok_or_else(|| anyhow!("unknown artifact upload_id: {upload_id}"))?;

        if state.closed {
            return Err(anyhow!("artifact upload already closed: {upload_id}"));
        }

        state
            .file
            .write_all(bytes)
            .with_context(|| format!("write artifact chunk {upload_id}"))?;
        state.hasher.update(bytes);
        state.size_bytes += bytes.len() as u64;

        Ok(state.size_bytes)
    }

    pub async fn finish(&self, upload_id: &str) -> Result<ArtifactCompleted> {
        let Some((_, mut state)) = self.uploads.remove(upload_id) else {
            return Err(anyhow!("unknown artifact upload_id: {upload_id}"));
        };

        state.closed = true;
        state
            .file
            .flush()
            .with_context(|| format!("flush artifact upload {upload_id}"))?;
        state
            .file
            .sync_all()
            .with_context(|| format!("sync artifact upload {upload_id}"))?;
        drop(state.file);

        let digest = state.hasher.finalize();
        let sha256 = hex::encode(digest);
        let object_key = self.object_key_for(&state.source_id, &state.artifact_kind, &state.filename);

        let completed = self
            .upload_path_and_delete(
                state.upload_id,
                state.source_id,
                state.artifact_kind,
                object_key,
                state.temp_path,
                state.content_type,
                state.config_hash,
            )
            .await?;

        if completed.sha256 != sha256 {
            return Err(anyhow!(
                "artifact sha mismatch after upload prep: expected {}, got {}",
                sha256,
                completed.sha256
            ));
        }

        Ok(completed)
    }

    pub fn abort(&self, upload_id: &str) -> Result<()> {
        let Some((_, state)) = self.uploads.remove(upload_id) else {
            return Ok(());
        };

        drop(state.file);
        if state.temp_path.exists() {
            fs::remove_file(&state.temp_path)
                .with_context(|| format!("delete aborted artifact {}", state.temp_path.display()))?;
        }
        Ok(())
    }

    fn object_key_for(&self, source_id: &str, artifact_kind: &str, filename: &str) -> String {
        let stamp = Utc::now().format("%Y/%m/%d");
        let filename = safe_name(filename);
        join_object_key(
            &self.cfg.prefix,
            &format!(
                "{}/{}/{}/{}",
                safe_name(source_id),
                safe_name(artifact_kind),
                stamp,
                filename
            ),
        )
    }

    async fn upload_path_and_delete(
        &self,
        upload_id: String,
        source_id: String,
        artifact_kind: String,
        object_key: String,
        path: PathBuf,
        content_type: String,
        config_hash: Option<String>,
    ) -> Result<ArtifactCompleted> {
        let uploader = self.uploader.clone();
        let bucket = self.cfg.bucket.clone();

        let size_bytes = fs::metadata(&path)
            .with_context(|| format!("stat artifact {}", path.display()))?
            .len();

        let sha256 = sha256_file_blocking(&path)
            .with_context(|| format!("hash artifact {}", path.display()))?;

        let upload_receipt = uploader
            .upload_file(&object_key, &path, &content_type)
            .await
            .with_context(|| format!("upload artifact {}", path.display()))?;

        task::spawn_blocking({
            let path = path.clone();
            move || fs::remove_file(path)
        })
        .await??;

        info!(object_key=%object_key, bytes=size_bytes, "artifact uploaded and temp deleted");

        Ok(ArtifactCompleted {
            upload_id,
            source_id,
            artifact_kind,
            bucket,
            object_key,
            size_bytes,
            sha256,
            content_type,
            config_hash,
            completed_at: Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
            upload_receipt,
        })
    }
}

fn is_artifact_temp(path: &Path) -> bool {
    path.file_name()
        .and_then(|s| s.to_str())
        .map(|s| s.ends_with(".artifact.part"))
        .unwrap_or(false)
}

fn sha256_file_blocking(path: &Path) -> Result<String> {
    let mut file = File::open(path).with_context(|| format!("open {}", path.display()))?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 1024 * 1024];

    loop {
        let n = std::io::Read::read(&mut file, &mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }

    Ok(hex::encode(hasher.finalize()))
}

fn join_object_key(prefix: &str, leaf: &str) -> String {
    let prefix = prefix.trim_matches('/');
    let leaf = leaf.trim_start_matches('/');

    if prefix.is_empty() {
        leaf.to_string()
    } else {
        format!("{prefix}/{leaf}")
    }
}

fn safe_name(value: &str) -> String {
    value
        .chars()
        .map(|c| match c {
            'a'..='z' | 'A'..='Z' | '0'..='9' | '-' | '_' | '.' => c,
            _ => '_',
        })
        .collect()
}
