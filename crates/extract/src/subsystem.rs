use std::{collections::BTreeSet, sync::Arc};

use proto::{
    component::{ComponentContract, ComponentDescriptor, HostCapability},
    work::{StepKind, WorkEnvelope},
};
use vrun::{ComponentOutput, ExecutionPolicy, Vrun};

use crate::{
    ArtifactAccess, ExtractionManifest, ExtractionOutputPublisher, FailureDisposition, StageKind,
    WorkBus,
};

const MAXIMUM_MANIFEST_BYTES: u64 = 4 * 1024 * 1024;

pub struct ExtractSubsystem {
    publisher: Arc<dyn ExtractionOutputPublisher>,
}

impl ExtractSubsystem {
    pub fn new(publisher: Arc<dyn ExtractionOutputPublisher>) -> Self {
        Self { publisher }
    }

    pub fn authorize(
        &self,
        envelope: &WorkEnvelope,
        descriptor: &ComponentDescriptor,
        manifest: &ExtractionManifest,
    ) -> anyhow::Result<ExecutionPolicy> {
        anyhow::ensure!(
            envelope.step == StepKind::Extract,
            "extract worker received a non-extraction step"
        );
        let stage = manifest
            .stage(&envelope.step_id)
            .ok_or_else(|| anyhow::anyhow!("extraction manifest has no requested stage"))?;
        anyhow::ensure!(
            stage.component_id == descriptor.component_id,
            "stage component id does not match the descriptor"
        );
        anyhow::ensure!(
            stage.component_version == descriptor.version,
            "stage component version does not match the descriptor"
        );
        anyhow::ensure!(
            stage.kind.contract() == descriptor.implements,
            "stage kind does not match the component contract"
        );
        anyhow::ensure!(
            stage.emits == descriptor.emits,
            "stage outputs do not match the component descriptor"
        );
        let input_contracts = envelope
            .inputs
            .iter()
            .map(|input| input.contract.clone())
            .collect::<BTreeSet<_>>();
        anyhow::ensure!(
            input_contracts == stage.accepts,
            "work inputs do not satisfy the stage contract"
        );
        anyhow::ensure!(
            descriptor
                .required_capabilities
                .is_subset(&stage.allowed_host_capabilities),
            "component requested a host capability not granted by the stage"
        );
        anyhow::ensure!(
            !descriptor
                .required_capabilities
                .contains(&HostCapability::HttpApprovedSource),
            "extraction components cannot receive network capability"
        );
        Ok(ExecutionPolicy {
            maximum_memory_bytes: stage.limits.maximum_memory_bytes,
            maximum_fuel: stage.limits.maximum_fuel,
            timeout_ms: stage.limits.timeout_ms,
            maximum_output_bytes: stage.limits.maximum_output_bytes,
            allowed_host_capabilities: descriptor.required_capabilities.clone(),
        })
    }

    pub async fn finalize(
        &self,
        envelope: &WorkEnvelope,
        output: ComponentOutput,
    ) -> anyhow::Result<()> {
        anyhow::ensure!(
            envelope.step == StepKind::Extract,
            "cannot publish non-extraction output"
        );
        self.publisher
            .publish(
                &envelope.execution,
                &envelope.idempotency_key,
                &envelope.step_id,
                output.objects,
            )
            .await
    }
}

#[derive(Debug, Clone)]
pub struct ExtractWorkerConfig {
    pub maximum_descriptor_bytes: u64,
    pub maximum_manifest_bytes: u64,
    pub dead_letter_after_attempt: u32,
}

impl Default for ExtractWorkerConfig {
    fn default() -> Self {
        Self {
            maximum_descriptor_bytes: 4 * 1024 * 1024,
            maximum_manifest_bytes: MAXIMUM_MANIFEST_BYTES,
            dead_letter_after_attempt: 3,
        }
    }
}

pub struct ExtractWorker {
    config: ExtractWorkerConfig,
    bus: Arc<dyn WorkBus>,
    artifacts: Arc<dyn ArtifactAccess>,
    runtime: Arc<Vrun>,
    subsystem: Arc<ExtractSubsystem>,
}

impl ExtractWorker {
    pub fn new(
        config: ExtractWorkerConfig,
        bus: Arc<dyn WorkBus>,
        artifacts: Arc<dyn ArtifactAccess>,
        runtime: Arc<Vrun>,
        subsystem: Arc<ExtractSubsystem>,
    ) -> anyhow::Result<Self> {
        anyhow::ensure!(
            config.maximum_descriptor_bytes > 0,
            "descriptor limit must be positive"
        );
        anyhow::ensure!(
            config.maximum_manifest_bytes > 0,
            "manifest limit must be positive"
        );
        Ok(Self {
            config,
            bus,
            artifacts,
            runtime,
            subsystem,
        })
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
        anyhow::ensure!(
            envelope.step == StepKind::Extract,
            "extract worker received a non-extraction step"
        );
        let manifest_artifact = self.artifacts.resolve_signed(&envelope.manifest).await?;
        let manifest_bytes = self
            .artifacts
            .read_bounded(&manifest_artifact, self.config.maximum_manifest_bytes)
            .await?;
        let manifest: ExtractionManifest = serde_json::from_slice(&manifest_bytes)?;

        let descriptor_artifact = self
            .artifacts
            .resolve_signed(&envelope.component_descriptor)
            .await?;
        let descriptor_bytes = self
            .artifacts
            .read_bounded(&descriptor_artifact, self.config.maximum_descriptor_bytes)
            .await?;
        let descriptor: ComponentDescriptor = serde_json::from_slice(&descriptor_bytes)?;
        let policy = self.subsystem.authorize(envelope, &descriptor, &manifest)?;

        let component = self.artifacts.resolve_object(&descriptor.artifact).await?;
        let mut inputs = Vec::with_capacity(envelope.inputs.len());
        for input in &envelope.inputs {
            inputs.push(self.artifacts.resolve_object(&input.object).await?);
        }
        let output = self
            .runtime
            .execute(&component, &inputs, &descriptor, envelope, &policy)
            .await?;
        validate_output(&descriptor, &policy, &output)?;
        self.subsystem.finalize(envelope, output).await
    }
}

fn validate_output(
    descriptor: &ComponentDescriptor,
    policy: &ExecutionPolicy,
    output: &ComponentOutput,
) -> anyhow::Result<()> {
    let mut output_bytes = 0_u64;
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
    Ok(())
}

impl StageKind {
    fn contract(self) -> ComponentContract {
        match self {
            Self::Decode => ComponentContract::DecodeDocument,
            Self::Segment => ComponentContract::SegmentDocument,
            Self::Analyze => ComponentContract::AnalyzeDocument,
        }
    }
}
