use std::sync::Arc;

use async_trait::async_trait;
use object_store::{ObjectStore, ObjectStoreExt, PutPayload, path::Path};
use valle_core::{
    jobs::Job,
    objects::{ContentDigest, ObjectRef},
    runtime::ComponentOutput,
    transport::{PublishedOutput, ResultEnvelope, ResultPublisher},
};

use crate::adapters::nats::aux::{validate_exact_subject, validate_object_prefix};

pub struct NatsResultPublisher {
    jetstream: async_nats::jetstream::Context,
    subject: String,
    system_id: String,
    tram_id: String,
    store_id: String,
    bucket: String,
    prefix: String,
    objects: Arc<dyn ObjectStore>,
}

impl NatsResultPublisher {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        jetstream: async_nats::jetstream::Context,
        subject: impl Into<String>,
        system_id: impl Into<String>,
        tram_id: impl Into<String>,
        store_id: impl Into<String>,
        bucket: impl Into<String>,
        prefix: impl Into<String>,
        objects: Arc<dyn ObjectStore>,
    ) -> anyhow::Result<Self> {
        let subject = subject.into();
        validate_exact_subject(&subject)?;
        let prefix = prefix.into();
        validate_object_prefix(&prefix)?;
        Ok(Self {
            jetstream,
            subject,
            system_id: system_id.into(),
            tram_id: tram_id.into(),
            store_id: store_id.into(),
            bucket: bucket.into(),
            prefix,
            objects,
        })
    }

    async fn materialize(
        &self,
        job: &Job,
        output: &ComponentOutput,
    ) -> anyhow::Result<PublishedOutput> {
        let digest = ContentDigest::blake3(blake3::hash(&output.bytes).to_hex().to_string())?;
        let key = format!(
            "{}/{}/{}/{}",
            self.prefix,
            job.execution.execution_id,
            output.contract.as_str(),
            digest.hex()
        );
        self.objects
            .put(
                &Path::parse(&key)?,
                PutPayload::from_bytes(output.bytes.clone()),
            )
            .await?;
        Ok(PublishedOutput {
            contract: output.contract.clone(),
            object: ObjectRef::immutable(
                &self.store_id,
                &self.bucket,
                key,
                digest,
                output.bytes.len() as u64,
                "application/octet-stream",
            )?,
            emitted_records: output.emitted_records,
        })
    }
}

#[async_trait]
impl ResultPublisher for NatsResultPublisher {
    async fn publish(&self, job: &Job, outputs: &[ComponentOutput]) -> anyhow::Result<()> {
        let mut published = Vec::with_capacity(outputs.len());
        for output in outputs {
            published.push(self.materialize(job, output).await?);
        }
        let envelope = ResultEnvelope {
            schema_version: 1,
            system_id: self.system_id.clone(),
            tram_id: self.tram_id.clone(),
            job_id: job.id.clone(),
            execution_id: job.execution.execution_id.clone(),
            trace_id: job.execution.trace_id.clone(),
            binding_id: job.binding_id.clone(),
            outputs: published,
        };
        let mut headers = async_nats::HeaderMap::new();
        headers.insert("Nats-Msg-Id", format!("{}:result", job.id));
        self.jetstream
            .publish_with_headers(
                self.subject.clone(),
                headers,
                serde_json::to_vec(&envelope)?.into(),
            )
            .await?
            .await?;
        Ok(())
    }
}
