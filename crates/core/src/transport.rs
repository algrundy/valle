use async_trait::async_trait;
use serde::{Deserialize, Serialize};

use crate::{
    components::ContractId, context::ExecutionContext, jobs::Job, objects::ObjectRef,
    runtime::ComponentOutput, workflow::WorkflowState,
};

/// The durable NATS payload for one unit of work. The outer identity prevents
/// a valid job for one tram from being replayed into another tram's consumer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkEnvelope {
    pub schema_version: u32,
    pub system_id: String,
    pub tram_id: String,
    pub job: Job,
}

impl WorkEnvelope {
    pub fn validate_for(&self, system_id: &str, tram_id: &str) -> anyhow::Result<()> {
        anyhow::ensure!(
            self.schema_version > 0,
            "work envelope schema version must be positive"
        );
        anyhow::ensure!(
            self.system_id == system_id,
            "work envelope system does not match the pinned tram"
        );
        anyhow::ensure!(
            self.tram_id == tram_id,
            "work envelope tram does not match the pinned tram"
        );
        self.job.validate()?;
        if let Some(workflow) = &self.job.workflow {
            anyhow::ensure!(
                workflow.plan.world_id == self.system_id,
                "workflow world does not match work envelope"
            );
        }
        Ok(())
    }
}

/// A result is published only after its bytes have been durably materialized.
/// NATS carries references, not potentially multi-megabyte component output.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResultEnvelope {
    pub schema_version: u32,
    pub system_id: String,
    pub tram_id: String,
    pub job_id: String,
    pub execution_id: String,
    pub trace_id: String,
    pub binding_id: String,
    pub outputs: Vec<PublishedOutput>,
    /// Present for routed results. Older result consumers can still read v1.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub execution: Option<ExecutionContext>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workflow: Option<WorkflowState>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PublishedOutput {
    pub contract: ContractId,
    pub object: ObjectRef,
    pub emitted_records: u64,
}

#[derive(Debug, Clone)]
pub struct Delivery {
    pub token: String,
    pub job: Job,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FailureDisposition {
    Retry,
    DeadLetter,
}

#[async_trait]
pub trait WorkSource: Send + Sync {
    async fn receive(&self) -> anyhow::Result<Option<Delivery>>;
    async fn acknowledge(&self, token: &str) -> anyhow::Result<()>;
    async fn fail(
        &self,
        token: &str,
        disposition: FailureDisposition,
        reason: &str,
    ) -> anyhow::Result<()>;
}

/// Publishes component output: bytes that must first be materialized into
/// durable object storage, because NATS carries references and not
/// potentially multi-megabyte payloads.
#[async_trait]
pub trait ResultPublisher: Send + Sync {
    async fn publish(&self, job: &Job, outputs: &[ComponentOutput]) -> anyhow::Result<()>;
}

/// Publishes output that is *already* durable.
///
/// A native service writes its result to object storage itself and hands back
/// the reference. Round-tripping those bytes through the worker — download,
/// re-hash, re-upload — would double the storage traffic, put every service's
/// result size into the worker's memory budget, and produce a second object
/// that says the same thing as the first. So the service lane publishes what
/// the service already published.
///
/// This is deliberately a second, narrow trait rather than a widened
/// [`ResultPublisher`]: the component lane's byte-oriented contract is
/// unchanged, and its implementations and tests do not move.
#[async_trait]
pub trait PublishedResultPublisher: Send + Sync {
    async fn publish_references(
        &self,
        job: &Job,
        outputs: &[PublishedOutput],
    ) -> anyhow::Result<()>;
}
