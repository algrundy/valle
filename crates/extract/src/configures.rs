use async_trait::async_trait;
use extract::{
    ArtifactAccess, ExtractionOutputPublisher, NatsExtractBus, NatsExtractBusConfig,
    StdoutOutputPublisher, WasmtimeComponentEngine, WorkBus,
};
use proto::object::{DigestAlgorithm, ObjectRef, SignedObjectRef};
use std::sync::Arc;
use vartifact::{
    ArtifactCache, ArtifactPolicy, ArtifactReference, ArtifactResolver, ContentDigest,
    DevelopmentAllowUnsigned, MinioConfig, ObjectStoreSource, VerifiedArtifact,
};
use vrun::ComponentEngine;

use crate::Config;

pub async fn configure_artifacts(
    configuration: &Config,
) -> anyhow::Result<Arc<dyn ArtifactAccess>> {
    let source = ObjectStoreSource::minio(&MinioConfig {
        endpoint: configuration.minio_endpoint.clone(),
        bucket: configuration.minio_bucket.clone(),
        region: configuration.minio_region.clone(),
        access_key: configuration.minio_access_key.clone(),
        secret_key: configuration.minio_secret_key.clone(),
        allow_http: configuration.minio_allow_http,
    })?;

    let policy = ArtifactPolicy::new(
        [configuration.minio_bucket.clone()],
        configuration.maximum_artifact_bytes,
    )?;

    let resolver = ArtifactResolver::new(
        Arc::new(source),
        Arc::new(DevelopmentAllowUnsigned),
        ArtifactCache::new(configuration.artifact_cache.clone()),
        policy,
    );

    Ok(Arc::new(VirgilArtifactAccess {
        resolver,
        component_bucket: configuration.minio_bucket.clone(),
    }))
}

struct VirgilArtifactAccess {
    resolver: ArtifactResolver,
    component_bucket: String,
}

#[async_trait]
impl ArtifactAccess for VirgilArtifactAccess {
    async fn resolve_signed(&self, signed: &SignedObjectRef) -> anyhow::Result<VerifiedArtifact> {
        let reference = self.reference(signed.object())?;

        Ok(self.resolver.resolve(&reference).await?)
    }

    async fn resolve_object(&self, object: &ObjectRef) -> anyhow::Result<VerifiedArtifact> {
        let reference = self.reference(object)?;

        Ok(self.resolver.resolve(&reference).await?)
    }

    async fn read_bounded(
        &self,
        artifact: &VerifiedArtifact,
        maximum_bytes: u64,
    ) -> anyhow::Result<Vec<u8>> {
        let metadata = tokio::fs::metadata(artifact.path()).await?;

        anyhow::ensure!(
            metadata.is_file(),
            "verified artifact is not a regular file"
        );

        anyhow::ensure!(
            metadata.len() <= maximum_bytes,
            "verified artifact is {} bytes, exceeding the {}-byte read limit",
            metadata.len(),
            maximum_bytes,
        );

        Ok(tokio::fs::read(artifact.path()).await?)
    }
}

impl VirgilArtifactAccess {
    fn reference(&self, object: &ObjectRef) -> anyhow::Result<ArtifactReference> {
        let algorithm = match object.digest().algorithm() {
            DigestAlgorithm::Blake3 => "blake3",
            DigestAlgorithm::Sha256 => {
                anyhow::bail!("Vact component artifacts must use BLAKE3")
            }
        };

        Ok(ArtifactReference {
            // For this first proof, Extract is configured for one
            // authoritative component bucket.
            key: object.object_key().to_owned(),
            digest: ContentDigest {
                algorithm: algorithm.to_owned(),
                value: object.digest().hex().to_owned(),
            },
            size_bytes: object.size_bytes(),

            // DevelopmentAllowUnsigned intentionally ignores this.
            // Felix will replace this path.
            authorization: Vec::new(),
            bucket: self.component_bucket.clone(),
        })
    }
}

pub(crate) async fn configure_component_engine(
    _configuration: &Config,
) -> anyhow::Result<Arc<dyn ComponentEngine>> {
    Ok(Arc::new(WasmtimeComponentEngine::new()?))
}

pub(crate) async fn configure_work_bus(configuration: &Config) -> anyhow::Result<Arc<dyn WorkBus>> {
    let bus = NatsExtractBus::connect(NatsExtractBusConfig {
        server_url: configuration.nats_url.clone(),
        stream: configuration.nats_stream.clone(),
        consumer: configuration.nats_consumer.clone(),
        filter_subject: configuration.nats_subject.clone(),
        maximum_deliveries: configuration.nats_maximum_deliveries,
    })
    .await?;
    Ok(Arc::new(bus))
}

pub(crate) async fn configure_output_publisher(
    _configuration: &Config,
) -> anyhow::Result<Arc<dyn ExtractionOutputPublisher>> {
    Ok(Arc::new(StdoutOutputPublisher))
}
