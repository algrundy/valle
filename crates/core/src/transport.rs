use async_trait::async_trait;
use serde::{Deserialize, Serialize};

use crate::{components::ContractId, jobs::Job, objects::ObjectRef, runtime::ComponentOutput};

/// The durable NATS payload for one unit of work. The outer identity prevents
/// a valid job for one tram from being replayed into another tram's consumer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkEnvelope {
    pub schema_version: u32,
    pub subsystem_id: String,
    pub tram_id: String,
    pub job: Job,
}

impl WorkEnvelope {
    pub fn validate_for(&self, subsystem_id: &str, tram_id: &str) -> anyhow::Result<()> {
        anyhow::ensure!(
            self.schema_version > 0,
            "work envelope schema version must be positive"
        );
        anyhow::ensure!(
            self.subsystem_id == subsystem_id,
            "work envelope subsystem does not match the pinned tram"
        );
        anyhow::ensure!(
            self.tram_id == tram_id,
            "work envelope tram does not match the pinned tram"
        );
        self.job.validate()
    }
}

/// A result is published only after its bytes have been durably materialized.
/// NATS carries references, not potentially multi-megabyte component output.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResultEnvelope {
    pub schema_version: u32,
    pub subsystem_id: String,
    pub tram_id: String,
    pub job_id: String,
    pub execution_id: String,
    pub trace_id: String,
    pub binding_id: String,
    pub outputs: Vec<PublishedOutput>,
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

#[async_trait]
pub trait ResultPublisher: Send + Sync {
    async fn publish(&self, job: &Job, outputs: &[ComponentOutput]) -> anyhow::Result<()>;
}
