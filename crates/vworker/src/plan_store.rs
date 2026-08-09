use std::sync::Arc;

use async_trait::async_trait;
use bytes::Bytes;
use object_store::{ObjectStore, ObjectStoreExt, aws::AmazonS3Builder, path::Path as ObjectPath};

use crate::PlanObjectRef;

#[async_trait]
pub trait PlanBlobStore: Send + Sync {
    async fn get(&self, object: &PlanObjectRef, maximum_bytes: usize) -> anyhow::Result<Bytes>;
}

pub struct MinioPlanStore {
    bucket: String,
    store: Arc<dyn ObjectStore>,
}

impl MinioPlanStore {
    pub fn from_environment(bucket: impl Into<String>) -> anyhow::Result<Self> {
        let bucket = bucket.into();
        let endpoint = required("MINIO_ENDPOINT")?;
        let region = optional("MINIO_REGION", "us-east-1");
        let access_key = required("MINIO_ACCESS_KEY")?;
        let secret_key = required("MINIO_SECRET_KEY")?;
        let allow_http = boolean("MINIO_ALLOW_HTTP", false)?;
        let store = AmazonS3Builder::new()
            .with_endpoint(endpoint)
            .with_bucket_name(&bucket)
            .with_region(region)
            .with_access_key_id(access_key)
            .with_secret_access_key(secret_key)
            .with_allow_http(allow_http)
            .with_virtual_hosted_style_request(false)
            .build()?;
        Ok(Self {
            bucket,
            store: Arc::new(store),
        })
    }
}

#[async_trait]
impl PlanBlobStore for MinioPlanStore {
    async fn get(&self, object: &PlanObjectRef, maximum_bytes: usize) -> anyhow::Result<Bytes> {
        anyhow::ensure!(
            object.bucket == self.bucket,
            "plan reference bucket does not match the configured MinIO bucket"
        );
        let path = ObjectPath::parse(&object.key)?;
        let result = self.store.get(&path).await?;
        anyhow::ensure!(
            result.meta.size <= u64::try_from(maximum_bytes)?,
            "worker plan object exceeds the startup limit"
        );
        let bytes = result.bytes().await?;
        anyhow::ensure!(
            bytes.len() <= maximum_bytes,
            "worker plan object exceeds the startup limit"
        );
        Ok(bytes)
    }
}

fn required(name: &str) -> anyhow::Result<String> {
    let value = std::env::var(name).map_err(|_| anyhow::anyhow!("{name} is required"))?;
    anyhow::ensure!(!value.trim().is_empty(), "{name} cannot be empty");
    Ok(value)
}

fn optional(name: &str, default: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| default.to_owned())
}

fn boolean(name: &str, default: bool) -> anyhow::Result<bool> {
    match std::env::var(name) {
        Ok(value) => match value.trim().to_ascii_lowercase().as_str() {
            "true" | "1" | "yes" | "on" => Ok(true),
            "false" | "0" | "no" | "off" => Ok(false),
            _ => anyhow::bail!("{name} must be a boolean"),
        },
        Err(std::env::VarError::NotPresent) => Ok(default),
        Err(error) => Err(error.into()),
    }
}
