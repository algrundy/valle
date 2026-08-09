use std::{pin::Pin, sync::Arc};

use async_trait::async_trait;
use bytes::Bytes;
use futures::Stream;
use object_store::{ObjectStore, ObjectStoreExt, aws::AmazonS3Builder, path::Path as ObjectPath};

use crate::{ArtifactError, ArtifactReference};

pub type ArtifactStream =
    Pin<Box<dyn Stream<Item = Result<Bytes, ArtifactError>> + Send + 'static>>;

#[async_trait]
pub trait ArtifactSource: Send + Sync {
    async fn stream(&self, reference: &ArtifactReference) -> Result<ArtifactStream, ArtifactError>;
}

pub struct ObjectStoreSource {
    store: Arc<dyn ObjectStore>,
}

impl ObjectStoreSource {
    pub fn new(store: Arc<dyn ObjectStore>) -> Self {
        Self { store }
    }
}

#[async_trait]
impl ArtifactSource for ObjectStoreSource {
    async fn stream(&self, reference: &ArtifactReference) -> Result<ArtifactStream, ArtifactError> {
        let path = ObjectPath::parse(&reference.key)?;
        let result = self.store.get(&path).await?;
        let stream = result.into_stream().map_err(ArtifactError::Storage);
        Ok(Box::pin(stream))
    }
}

#[derive(Debug, Clone)]
pub struct MinioConfig {
    pub endpoint: String,
    pub bucket: String,
    pub region: String,
    pub access_key: String,
    pub secret_key: String,
    pub allow_http: bool,
}

impl ObjectStoreSource {
    pub fn minio(configuration: &MinioConfig) -> Result<Self, ArtifactError> {
        let store = AmazonS3Builder::new()
            .with_endpoint(&configuration.endpoint)
            .with_bucket_name(&configuration.bucket)
            .with_region(&configuration.region)
            .with_access_key_id(&configuration.access_key)
            .with_secret_access_key(&configuration.secret_key)
            .with_allow_http(configuration.allow_http)
            .with_virtual_hosted_style_request(false)
            .build()?;
        Ok(Self::new(Arc::new(store)))
    }
}

use futures::TryStreamExt;
