// gumbot/src/storage/minio.rs

use aws_sdk_s3::{Client, primitives::ByteStream};

#[derive(Clone)]
pub struct MinioStore {
    client: Client,
    bucket: String,
}

impl MinioStore {
    pub fn new(client: Client, bucket: impl Into<String>) -> Self {
        Self {
            client,
            bucket: bucket.into(),
        }
    }

    pub async fn put_bytes(
        &self,
        key: &str,
        bytes: Vec<u8>,
        content_type: Option<&str>,
    ) -> anyhow::Result<()> {
        let mut req = self
            .client
            .put_object()
            .bucket(&self.bucket)
            .key(key)
            .body(ByteStream::from(bytes));

        if let Some(content_type) = content_type {
            req = req.content_type(content_type);
        }

        req.send().await?;

        Ok(())
    }
}
