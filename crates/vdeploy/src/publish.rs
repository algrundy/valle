use bytes::Bytes;
use object_store::{ObjectStore, ObjectStoreExt, PutPayload, aws::AmazonS3Builder, path::Path};

use crate::{CompiledPlan, PublishedPlan};

#[derive(Debug, Clone)]
pub struct MinioConfig {
    pub endpoint: String,
    pub bucket: String,
    pub region: String,
    pub access_key: String,
    pub secret_key: String,
    pub allow_http: bool,
}

pub fn minio_store(config: &MinioConfig) -> anyhow::Result<Box<dyn ObjectStore>> {
    Ok(Box::new(
        AmazonS3Builder::new()
            .with_endpoint(&config.endpoint)
            .with_bucket_name(&config.bucket)
            .with_region(&config.region)
            .with_access_key_id(&config.access_key)
            .with_secret_access_key(&config.secret_key)
            .with_allow_http(config.allow_http)
            .with_virtual_hosted_style_request(false)
            .build()?,
    ))
}

pub async fn publish(
    store: &dyn ObjectStore,
    compiled: &CompiledPlan,
    bucket: &str,
) -> anyhow::Result<PublishedPlan> {
    let key = compiled.object_key();
    let path = Path::parse(&key)?;
    store
        .put(
            &path,
            PutPayload::from(Bytes::copy_from_slice(&compiled.bytes)),
        )
        .await?;
    Ok(compiled.reference("primary", bucket))
}
