//! Immutable staged capture objects.
//!
//! Layout under the staging prefix:
//! - `bodies/<capture_id>/<attempt_id>.body`: representation bytes, streamed.
//!   Attempt-unique, so concurrent or repeated attempts never overwrite.
//! - `manifests/<capture_id>.json`: the capture reference, written with
//!   create-only semantics *after* the body commits. It is the commit point:
//!   the first manifest wins, and later attempts reuse it instead of creating a
//!   second logical capture. Bodies without a manifest are orphans.
use anyhow::{Context, Result, bail, ensure};
use bytes::Bytes;
use object_store::{
    MultipartUpload, ObjectStore, ObjectStoreExt, PutMode, PutOptions, PutPayload,
    aws::AmazonS3Builder, local::LocalFileSystem, path::Path as ObjectPath,
};
use sha2::{Digest, Sha256};
use std::sync::Arc;
use vcapture::capture::{CaptureRef, STAGED_BODY_PREFIX, STAGING_STORE, StagedObject};

pub fn open_store(url: &str) -> Result<Arc<dyn ObjectStore>> {
    if let Some(path) = url.strip_prefix("file://") {
        std::fs::create_dir_all(path).context("create staging directory")?;
        return Ok(Arc::new(LocalFileSystem::new_with_prefix(path)?));
    }
    let bucket = url
        .strip_prefix("s3://")
        .context("staging url must be file:// or s3://")?;
    let env = |name: &str| {
        std::env::var(name).map_err(|_| anyhow::anyhow!("{name} is required for s3 staging"))
    };
    let store = AmazonS3Builder::new()
        .with_endpoint(env("MINIO_ENDPOINT")?)
        .with_bucket_name(bucket)
        .with_region(std::env::var("MINIO_REGION").unwrap_or_else(|_| "us-east-1".into()))
        .with_access_key_id(env("MINIO_ACCESS_KEY")?)
        .with_secret_access_key(env("MINIO_SECRET_KEY")?)
        .with_allow_http(matches!(
            std::env::var("MINIO_ALLOW_HTTP").as_deref(),
            Ok("1" | "true" | "yes" | "on")
        ))
        .with_virtual_hosted_style_request(false)
        .build()?;
    Ok(Arc::new(store))
}

#[derive(Clone)]
pub struct Staging {
    store: Arc<dyn ObjectStore>,
    prefix: String,
    part_size: usize,
}

pub enum ManifestCommit {
    Committed,
    /// Another attempt committed first; use its reference.
    AlreadyCommitted(Box<CaptureRef>),
}

impl Staging {
    pub fn new(store: Arc<dyn ObjectStore>, prefix: &str, part_size: usize) -> Self {
        let prefix = prefix.trim_matches('/');
        Self {
            store,
            prefix: if prefix.is_empty() {
                String::new()
            } else {
                format!("{prefix}/")
            },
            part_size,
        }
    }

    fn path(&self, key: &str) -> ObjectPath {
        ObjectPath::from(format!("{}{key}", self.prefix))
    }

    fn manifest_key(capture_id: &str) -> String {
        format!("manifests/{capture_id}.json")
    }

    pub async fn existing_manifest(&self, capture_id: &str) -> Result<Option<CaptureRef>> {
        match self
            .store
            .get(&self.path(&Self::manifest_key(capture_id)))
            .await
        {
            Ok(result) => {
                let bytes = result.bytes().await?;
                let capture: CaptureRef =
                    serde_json::from_slice(&bytes).context("corrupt staged manifest")?;
                capture.validate()?;
                ensure!(
                    capture.capture_id == capture_id,
                    "manifest belongs to another capture"
                );
                Ok(Some(capture))
            }
            Err(object_store::Error::NotFound { .. }) => Ok(None),
            Err(error) => Err(error.into()),
        }
    }

    pub async fn read_verified_body(&self, capture: &CaptureRef) -> Result<Bytes> {
        let result = self.store.get(&self.path(&capture.body.key)).await?;
        ensure!(result.meta.size == capture.body.size, "staged capture size changed");
        let bytes = result.bytes().await?;
        ensure!(bytes.len() as u64 == capture.body.size, "staged capture length changed");
        ensure!(hex::encode(Sha256::digest(&bytes)) == capture.body.sha256, "staged capture digest changed");
        Ok(bytes)
    }

    pub fn body_writer(&self, capture_id: &str, attempt_id: &str) -> BodyWriter {
        let key = format!("{STAGED_BODY_PREFIX}{capture_id}/{attempt_id}.body");
        BodyWriter {
            store: self.store.clone(),
            path: self.path(&key),
            key,
            part_size: self.part_size,
            buffer: Vec::new(),
            upload: None,
            hasher: Sha256::new(),
            size: 0,
        }
    }

    pub async fn commit_manifest(&self, capture: &CaptureRef) -> Result<ManifestCommit> {
        capture.validate()?;
        let bytes = serde_json::to_vec(capture)?;
        let options = PutOptions {
            mode: PutMode::Create,
            ..Default::default()
        };
        match self
            .store
            .put_opts(
                &self.path(&Self::manifest_key(&capture.capture_id)),
                bytes.into(),
                options,
            )
            .await
        {
            Ok(_) => Ok(ManifestCommit::Committed),
            Err(object_store::Error::AlreadyExists { .. }) => {
                let existing = self
                    .existing_manifest(&capture.capture_id)
                    .await?
                    .context("manifest exists but cannot be read")?;
                Ok(ManifestCommit::AlreadyCommitted(Box::new(existing)))
            }
            Err(error) => Err(error.into()),
        }
    }

    /// Best-effort cleanup of an orphaned attempt body.
    pub async fn discard(&self, key: &str) {
        let _ = self.store.delete(&self.path(key)).await;
    }

    /// Write/read/delete probe for readiness and `vproxy check`.
    pub async fn probe(&self) -> Result<()> {
        let path = self.path(&format!("probes/{}.probe", uuid::Uuid::now_v7()));
        self.store
            .put(&path, Bytes::from_static(b"vproxy").into())
            .await?;
        let read = self.store.get(&path).await?.bytes().await?;
        self.store.delete(&path).await?;
        ensure!(
            read.as_ref() == b"vproxy",
            "staging probe read back different bytes"
        );
        Ok(())
    }
}

/// Streams one attempt's body. Holds at most one part (`part_size`) plus the
/// chunk being appended; parts upload sequentially so memory stays bounded.
pub struct BodyWriter {
    store: Arc<dyn ObjectStore>,
    path: ObjectPath,
    key: String,
    part_size: usize,
    buffer: Vec<u8>,
    upload: Option<Box<dyn MultipartUpload>>,
    hasher: Sha256,
    size: u64,
}

impl BodyWriter {
    pub fn key(&self) -> &str {
        &self.key
    }

    pub fn size(&self) -> u64 {
        self.size
    }

    pub async fn write(&mut self, chunk: &[u8]) -> Result<()> {
        self.hasher.update(chunk);
        self.size += chunk.len() as u64;
        self.buffer.extend_from_slice(chunk);
        while self.buffer.len() >= self.part_size {
            let rest = self.buffer.split_off(self.part_size);
            let part = std::mem::replace(&mut self.buffer, rest);
            if self.upload.is_none() {
                self.upload = Some(self.store.put_multipart(&self.path).await?);
            }
            let upload = self.upload.as_mut().expect("just created");
            upload.put_part(PutPayload::from(part)).await?;
        }
        Ok(())
    }

    /// Completes the object. Only after this returns are the bytes durable.
    pub async fn finish(mut self) -> Result<StagedObject> {
        let buffer = std::mem::take(&mut self.buffer);
        match self.upload.take() {
            None => {
                self.store.put(&self.path, buffer.into()).await?;
            }
            Some(mut upload) => {
                let result = async {
                    if !buffer.is_empty() {
                        upload.put_part(PutPayload::from(buffer)).await?;
                    }
                    upload.complete().await
                }
                .await;
                if let Err(error) = result {
                    let _ = upload.abort().await;
                    bail!(error);
                }
            }
        }
        Ok(StagedObject {
            store: STAGING_STORE.into(),
            key: self.key.clone(),
            size: self.size,
            sha256: hex::encode(self.hasher.clone().finalize()),
        })
    }

    pub async fn abort(mut self) {
        if let Some(mut upload) = self.upload.take() {
            let _ = upload.abort().await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;
    use vcapture::{capture::HeaderField, instructions::TemplateRef, page::PageMethod};

    fn staging(label: &str) -> (Staging, std::path::PathBuf) {
        let dir =
            std::env::temp_dir().join(format!("vproxy-staging-{label}-{}", uuid::Uuid::now_v7()));
        let store = open_store(&format!("file://{}", dir.display())).unwrap();
        (Staging::new(store, "prefix", 64 * 1024), dir)
    }

    fn capture(
        staged: StagedObject,
        attempt: &str,
        capture_id: &str,
        fetch_key: &str,
    ) -> CaptureRef {
        CaptureRef {
            schema_version: 1,
            capture_id: capture_id.into(),
            fetch_key: fetch_key.into(),
            job_id: format!("page-{fetch_key}-0"),
            attempt_id: attempt.into(),
            namespace: "test".into(),
            target: "docs".into(),
            method: PageMethod::Get,
            user_agent_profile: "research".into(),
            capture_policy: "html".into(),
            template: TemplateRef::fetch_page(),
            requested_url: "https://docs.example.org/a".into(),
            effective_url: "https://docs.example.org/a".into(),
            redirects: vec![],
            fetched_at: Utc::now(),
            remote_ip: None,
            protocol: "HTTP/1.1".into(),
            status: 200,
            response_headers: vec![HeaderField("content-type".into(), "text/html".into())],
            redacted_headers: vec![],
            content_type: Some("text/html".into()),
            content_encoding: None,
            body: staged,
            evidence_required: true,
        }
    }

    #[tokio::test]
    async fn multipart_body_and_first_manifest_wins() {
        let (staging, dir) = staging("multipart");
        let fetch_key = "a".repeat(64);
        let capture_id = vcapture::page::capture_id(&fetch_key).unwrap();
        // 300 KiB in uneven chunks with a 64 KiB part size: several parts.
        let body: Vec<u8> = (0..300 * 1024).map(|i| (i % 251) as u8).collect();
        let mut writer = staging.body_writer(&capture_id, "attempt-1");
        for chunk in body.chunks(10_007) {
            writer.write(chunk).await.unwrap();
        }
        let staged = writer.finish().await.unwrap();
        assert_eq!(staged.size, body.len() as u64);
        assert_eq!(staged.sha256, hex::encode(Sha256::digest(&body)));
        assert_eq!(
            std::fs::read(dir.join("prefix").join(&staged.key)).unwrap(),
            body
        );

        let first = capture(staged.clone(), "attempt-1", &capture_id, &fetch_key);
        assert!(matches!(
            staging.commit_manifest(&first).await.unwrap(),
            ManifestCommit::Committed
        ));
        let mut second_staged = staged.clone();
        second_staged.key = format!("bodies/{capture_id}/attempt-2.body");
        let second = capture(second_staged, "attempt-2", &capture_id, &fetch_key);
        match staging.commit_manifest(&second).await.unwrap() {
            ManifestCommit::AlreadyCommitted(existing) => {
                assert_eq!(existing.attempt_id, "attempt-1")
            }
            ManifestCommit::Committed => panic!("second manifest must not replace the first"),
        }
        assert_eq!(
            staging
                .existing_manifest(&capture_id)
                .await
                .unwrap()
                .unwrap()
                .attempt_id,
            "attempt-1"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn aborted_body_leaves_no_object() {
        let (staging, dir) = staging("abort");
        let capture_id = vcapture::page::capture_id(&"b".repeat(64)).unwrap();
        let mut writer = staging.body_writer(&capture_id, "attempt-1");
        writer.write(&vec![7u8; 200 * 1024]).await.unwrap();
        let key = writer.key().to_owned();
        writer.abort().await;
        assert!(!dir.join("prefix").join(key).exists());
        let _ = std::fs::remove_dir_all(dir);
    }
}
