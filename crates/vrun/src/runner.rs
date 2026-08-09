use std::sync::Arc;

use proto::{component::ComponentDescriptor, work::WorkEnvelope};

use crate::{
    BlobStore, ComponentEngine, DiskArtifactCache, FailureDisposition, ModuleCache, Subsystem,
    TrustVerifier, WorkBus,
};

#[derive(Debug, Clone)]
pub struct RunnerConfig {
    pub maximum_descriptor_bytes: u64,
    pub dead_letter_after_attempt: u32,
}

pub struct Runner {
    config: RunnerConfig,
    bus: Arc<dyn WorkBus>,
    blobs: Arc<dyn BlobStore>,
    verifier: Arc<dyn TrustVerifier>,
    engine: Arc<dyn ComponentEngine>,
    subsystem: Arc<dyn Subsystem>,
    disk_cache: DiskArtifactCache,
    module_cache: ModuleCache,
}

impl Runner {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        config: RunnerConfig,
        bus: Arc<dyn WorkBus>,
        blobs: Arc<dyn BlobStore>,
        verifier: Arc<dyn TrustVerifier>,
        engine: Arc<dyn ComponentEngine>,
        subsystem: Arc<dyn Subsystem>,
        disk_cache: DiskArtifactCache,
        module_cache: ModuleCache,
    ) -> Self {
        Self {
            config,
            bus,
            blobs,
            verifier,
            engine,
            subsystem,
            disk_cache,
            module_cache,
        }
    }

    pub async fn run(&self) -> anyhow::Result<()> {
        while let Some(delivery) = self.bus.receive().await? {
            match self.process(&delivery.envelope).await {
                Ok(()) => self.bus.acknowledge(&delivery.token).await?,
                Err(error) => {
                    let disposition =
                        if delivery.envelope.attempt >= self.config.dead_letter_after_attempt {
                            FailureDisposition::DeadLetter
                        } else {
                            FailureDisposition::Retry
                        };
                    self.bus
                        .fail(&delivery.token, disposition, &error.to_string())
                        .await?;
                }
            }
        }
        Ok(())
    }

    pub async fn process(&self, envelope: &WorkEnvelope) -> anyhow::Result<()> {
        self.verifier.verify(&envelope.manifest).await?;
        self.verifier.verify(&envelope.component_descriptor).await?;
        let manifest_path = self
            .disk_cache
            .materialize(envelope.manifest.object(), self.blobs.as_ref())
            .await?;
        let descriptor_path = self
            .disk_cache
            .materialize(envelope.component_descriptor.object(), self.blobs.as_ref())
            .await?;
        let descriptor_bytes = self
            .disk_cache
            .read_bounded(&descriptor_path, self.config.maximum_descriptor_bytes)
            .await?;
        let descriptor: ComponentDescriptor = serde_json::from_slice(&descriptor_bytes)?;
        let policy = self
            .subsystem
            .authorize(envelope, &descriptor, &manifest_path)
            .await?;
        let cache_key = descriptor.artifact.digest().hex();
        let component = match self.module_cache.get(cache_key).await? {
            Some(component) => component,
            None => {
                let wasm_path = self
                    .disk_cache
                    .materialize(&descriptor.artifact, self.blobs.as_ref())
                    .await?;
                let component = self.engine.compile(&descriptor, &wasm_path).await?;
                self.module_cache
                    .insert(cache_key.to_owned(), Arc::clone(&component))
                    .await?;
                component
            }
        };
        let output = self.engine.execute(component, envelope, &policy).await?;
        let mut output_bytes = 0u64;
        for item in &output.objects {
            anyhow::ensure!(
                descriptor.emits.contains(&item.contract),
                "component emitted an undeclared contract"
            );
            output_bytes = output_bytes
                .checked_add(item.object.size_bytes())
                .ok_or_else(|| anyhow::anyhow!("component output size overflow"))?;
        }
        anyhow::ensure!(
            output_bytes <= policy.maximum_output_bytes,
            "component output exceeded the stage limit"
        );
        self.subsystem.finalize(envelope, output).await
    }
}
