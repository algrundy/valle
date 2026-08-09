use std::{collections::BTreeSet, path::Path, sync::Arc};

use async_trait::async_trait;
use proto::{
    component::{ComponentContract, ComponentDescriptor, HostCapability},
    work::{StepKind, WorkEnvelope},
};
use vrun::{ComponentOutput, ExecutionPolicy, Subsystem};

use crate::{ExtractionManifest, ExtractionOutputPublisher, StageKind};

const MAXIMUM_MANIFEST_BYTES: u64 = 4 * 1024 * 1024;

pub struct ExtractSubsystem {
    publisher: Arc<dyn ExtractionOutputPublisher>,
}

impl ExtractSubsystem {
    pub fn new(publisher: Arc<dyn ExtractionOutputPublisher>) -> Self {
        Self { publisher }
    }
}

#[async_trait]
impl Subsystem for ExtractSubsystem {
    async fn authorize(
        &self,
        envelope: &WorkEnvelope,
        descriptor: &ComponentDescriptor,
        manifest_path: &Path,
    ) -> anyhow::Result<ExecutionPolicy> {
        anyhow::ensure!(
            envelope.step == StepKind::Extract,
            "extract runner received a non-extraction step"
        );
        let metadata = tokio::fs::metadata(manifest_path).await?;
        anyhow::ensure!(
            metadata.len() <= MAXIMUM_MANIFEST_BYTES,
            "extraction manifest exceeds the size limit"
        );
        let manifest: ExtractionManifest =
            serde_json::from_slice(&tokio::fs::read(manifest_path).await?)?;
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

    async fn finalize(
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

impl StageKind {
    fn contract(self) -> ComponentContract {
        match self {
            Self::Decode => ComponentContract::DecodeDocument,
            Self::Segment => ComponentContract::SegmentDocument,
            Self::Analyze => ComponentContract::AnalyzeDocument,
        }
    }
}
