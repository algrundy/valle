//! Object-store connections for the staging (read) and evidence (write) stores.
//!
//! S3 mirrors `vworker::adapters::minio::MinioConnection` exactly (same env
//! var names: `MINIO_ENDPOINT`, `MINIO_REGION`, `MINIO_ACCESS_KEY`,
//! `MINIO_SECRET_KEY`, `MINIO_ALLOW_HTTP`) so the fleet shares one
//! connection convention, without vnet taking a cross-daemon dependency on
//! vworker's crate just to reuse ~15 lines. `file:///dir` selects a local
//! filesystem store for development and tests.

use std::sync::Arc;

use object_store::{ObjectStore, aws::AmazonS3Builder, local::LocalFileSystem};

pub struct MinioConnection {
    endpoint: String,
    region: String,
    access_key: String,
    secret_key: String,
    allow_http: bool,
}

impl MinioConnection {
    pub fn from_environment() -> anyhow::Result<Self> {
        Ok(Self {
            endpoint: required("MINIO_ENDPOINT")?,
            region: optional("MINIO_REGION", "us-east-1"),
            access_key: required("MINIO_ACCESS_KEY")?,
            secret_key: required("MINIO_SECRET_KEY")?,
            allow_http: boolean("MINIO_ALLOW_HTTP", false)?,
        })
    }

    pub fn bucket(&self, bucket: &str) -> anyhow::Result<Arc<dyn ObjectStore>> {
        let store = AmazonS3Builder::new()
            .with_endpoint(&self.endpoint)
            .with_bucket_name(bucket)
            .with_region(&self.region)
            .with_access_key_id(&self.access_key)
            .with_secret_access_key(&self.secret_key)
            .with_allow_http(self.allow_http)
            .with_virtual_hosted_style_request(false)
            .build()?;
        Ok(Arc::new(store))
    }
}

/// `file:///absolute/dir` or `s3://bucket`.
pub fn open(url: &str) -> anyhow::Result<Arc<dyn ObjectStore>> {
    if let Some(path) = url.strip_prefix("file://") {
        std::fs::create_dir_all(path)?;
        return Ok(Arc::new(LocalFileSystem::new_with_prefix(path)?));
    }
    let bucket = url
        .strip_prefix("s3://")
        .ok_or_else(|| anyhow::anyhow!("store url must be file:///dir or s3://bucket"))?;
    MinioConnection::from_environment()?.bucket(bucket)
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
