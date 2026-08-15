use std::{
    collections::HashMap,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};

use async_trait::async_trait;
use futures_util::StreamExt;
use object_store::{ObjectStore, ObjectStoreExt, PutPayload, path::Path};
use serde::Serialize;
use tokio::sync::Mutex;
use virgil_core::{
    audit::{AuditEvent, AuditSink},
    jobs::Job,
    objects::{ContentDigest, ObjectRef},
    runtime::ComponentOutput,
    transport::{
        Delivery, FailureDisposition, PublishedOutput, ResultEnvelope, ResultPublisher,
        WorkEnvelope, WorkSource,
    },
};

/// Snoop's worker-side adapter. `record` returns only after JetStream's server
/// ACK, which is the durability boundary for required audit delivery.
pub struct SnoopAuditAdapter {
    jetstream: async_nats::jetstream::Context,
    subject: String,
}

impl SnoopAuditAdapter {
    pub fn new(
        jetstream: async_nats::jetstream::Context,
        subject: impl Into<String>,
    ) -> anyhow::Result<Self> {
        let subject = subject.into();
        validate_exact_subject(&subject)?;
        Ok(Self { jetstream, subject })
    }
}

#[async_trait]
impl AuditSink for SnoopAuditAdapter {
    async fn record(&self, event: &AuditEvent) -> anyhow::Result<()> {
        let payload = serde_json::to_vec(event)?;
        let mut headers = async_nats::HeaderMap::new();
        headers.insert("Nats-Msg-Id", event.event_id.as_str());
        self.jetstream
            .publish_with_headers(self.subject.clone(), headers, payload.into())
            .await?
            .await?;
        Ok(())
    }
}

pub type NatsAuditSink = SnoopAuditAdapter;

/// Pull-consumer adapter pinned to one exact subsystem, tram, and subject.
/// Malformed or cross-tram envelopes are terminated and copied to the dead
/// letter subject instead of stopping the worker or reaching component code.
pub struct NatsWorkSource {
    consumer: async_nats::jetstream::consumer::PullConsumer,
    jetstream: async_nats::jetstream::Context,
    expected_subject: String,
    subsystem_id: String,
    tram_id: String,
    dead_letter_subject: String,
    pending: Mutex<HashMap<String, async_nats::jetstream::Message>>,
    token_sequence: AtomicU64,
}

impl NatsWorkSource {
    pub fn new(
        consumer: async_nats::jetstream::consumer::PullConsumer,
        jetstream: async_nats::jetstream::Context,
        expected_subject: impl Into<String>,
        subsystem_id: impl Into<String>,
        tram_id: impl Into<String>,
        dead_letter_subject: impl Into<String>,
    ) -> anyhow::Result<Self> {
        let expected_subject = expected_subject.into();
        let dead_letter_subject = dead_letter_subject.into();
        validate_exact_subject(&expected_subject)?;
        validate_exact_subject(&dead_letter_subject)?;
        Ok(Self {
            consumer,
            jetstream,
            expected_subject,
            subsystem_id: subsystem_id.into(),
            tram_id: tram_id.into(),
            dead_letter_subject,
            pending: Mutex::new(HashMap::new()),
            token_sequence: AtomicU64::new(1),
        })
    }

    async fn reject(
        &self,
        message: &async_nats::jetstream::Message,
        reason: impl Into<String>,
    ) -> anyhow::Result<()> {
        #[derive(Serialize)]
        struct DeadLetter<'a> {
            schema_version: u32,
            reason: String,
            source_subject: &'a str,
            payload: &'a [u8],
        }

        let payload = serde_json::to_vec(&DeadLetter {
            schema_version: 1,
            reason: reason.into(),
            source_subject: message.subject.as_str(),
            payload: &message.payload,
        })?;
        self.jetstream
            .publish(self.dead_letter_subject.clone(), payload.into())
            .await?
            .await?;
        message
            .ack_with(async_nats::jetstream::AckKind::Term)
            .await
            .map_err(|error| anyhow::anyhow!(error.to_string()))?;
        Ok(())
    }
}

#[async_trait]
impl WorkSource for NatsWorkSource {
    async fn receive(&self) -> anyhow::Result<Option<Delivery>> {
        loop {
            let mut messages = self.consumer.fetch().max_messages(1).messages().await?;
            let Some(message) = messages.next().await else {
                continue;
            };
            let message = message.map_err(|error| anyhow::anyhow!(error.to_string()))?;
            if message.subject.as_str() != self.expected_subject {
                self.reject(&message, "message arrived on an unexpected subject")
                    .await?;
                continue;
            }
            let mut envelope: WorkEnvelope = match serde_json::from_slice(&message.payload) {
                Ok(envelope) => envelope,
                Err(error) => {
                    self.reject(&message, format!("invalid work envelope: {error}"))
                        .await?;
                    continue;
                }
            };
            if let Err(error) = envelope.validate_for(&self.subsystem_id, &self.tram_id) {
                self.reject(&message, error.to_string()).await?;
                continue;
            }
            let delivery_attempt = message
                .info()
                .map_err(|error| anyhow::anyhow!(error.to_string()))?
                .delivered
                .saturating_sub(1);
            envelope.job.attempt = u32::try_from(delivery_attempt).unwrap_or(u32::MAX);
            let token = format!(
                "{}:{}",
                envelope.job.id,
                self.token_sequence.fetch_add(1, Ordering::Relaxed)
            );
            anyhow::ensure!(
                self.pending
                    .lock()
                    .await
                    .insert(token.clone(), message)
                    .is_none(),
                "duplicate NATS delivery token"
            );
            return Ok(Some(Delivery {
                token,
                job: envelope.job,
            }));
        }
    }

    async fn acknowledge(&self, token: &str) -> anyhow::Result<()> {
        let message = self
            .pending
            .lock()
            .await
            .remove(token)
            .ok_or_else(|| anyhow::anyhow!("unknown NATS delivery token"))?;
        message
            .double_ack()
            .await
            .map_err(|error| anyhow::anyhow!(error.to_string()))?;
        Ok(())
    }

    async fn fail(
        &self,
        token: &str,
        disposition: FailureDisposition,
        reason: &str,
    ) -> anyhow::Result<()> {
        let message = self
            .pending
            .lock()
            .await
            .remove(token)
            .ok_or_else(|| anyhow::anyhow!("unknown NATS delivery token"))?;
        match disposition {
            FailureDisposition::Retry => message
                .ack_with(async_nats::jetstream::AckKind::Nak(None))
                .await
                .map_err(|error| anyhow::anyhow!(error.to_string()))?,
            FailureDisposition::DeadLetter => self.reject(&message, reason).await?,
        }
        Ok(())
    }
}

/// Materializes component outputs to one narrowly configured MinIO bucket,
/// then publishes a small reference envelope to the tram's result subject.
pub struct NatsResultPublisher {
    jetstream: async_nats::jetstream::Context,
    subject: String,
    subsystem_id: String,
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
        subsystem_id: impl Into<String>,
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
            subsystem_id: subsystem_id.into(),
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
            subsystem_id: self.subsystem_id.clone(),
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

fn validate_exact_subject(subject: &str) -> anyhow::Result<()> {
    anyhow::ensure!(!subject.is_empty(), "NATS subject is empty");
    anyhow::ensure!(
        subject
            .split('.')
            .all(|part| !part.is_empty() && part != "*" && part != ">"),
        "NATS subject must be exact"
    );
    Ok(())
}

fn validate_object_prefix(prefix: &str) -> anyhow::Result<()> {
    anyhow::ensure!(!prefix.starts_with('/'), "output prefix must be relative");
    anyhow::ensure!(
        !prefix
            .split('/')
            .any(|part| matches!(part, "" | "." | "..")),
        "output prefix contains an unsafe path segment"
    );
    Ok(())
}
