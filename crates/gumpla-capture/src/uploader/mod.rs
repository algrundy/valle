use std::path::Path;

use anyhow::Context;
use aws_sdk_s3::Client;
use aws_sdk_s3::primitives::ByteStream;

#[derive(Debug, Clone)]
pub struct ObjectStorageUploader {
    client: Client,
    bucket: String,
}

#[derive(Debug, Clone)]
pub struct UploadReceipt {
    pub bucket: String,
    pub object_key: String,
    pub content_type: String,
    pub bytes_uploaded: u64,
    pub etag: Option<String>,
}

impl ObjectStorageUploader {
    pub fn new(client: Client, bucket: impl Into<String>) -> Self {
        Self {
            client,
            bucket: bucket.into(),
        }
    }

    pub async fn upload_file(
        &self,
        object_key: &str,
        path: &Path,
        content_type: &str,
    ) -> anyhow::Result<UploadReceipt> {
        let metadata = tokio::fs::metadata(path)
            .await
            .with_context(|| format!("stat upload file {}", path.display()))?;

        let bytes_uploaded = metadata.len();

        let body = ByteStream::from_path(path)
            .await
            .with_context(|| format!("open upload file {}", path.display()))?;

        let output = self
            .client
            .put_object()
            .bucket(&self.bucket)
            .key(object_key)
            .content_type(content_type)
            .body(body)
            .send()
            .await
            .with_context(|| {
                format!(
                    "upload {} to s3://{}/{}",
                    path.display(),
                    self.bucket,
                    object_key
                )
            })?;

        Ok(UploadReceipt {
            bucket: self.bucket.clone(),
            object_key: object_key.to_string(),
            content_type: content_type.to_string(),
            bytes_uploaded,
            etag: output.e_tag().map(str::to_string),
        })
    }
}
