use std::{
    collections::HashMap,
    sync::atomic::{AtomicU64, Ordering},
};

use async_trait::async_trait;
use futures_util::StreamExt;
use serde::Serialize;
use tokio::sync::Mutex;
use valle_core::transport::{Delivery, FailureDisposition, WorkEnvelope, WorkSource};

use crate::adapters::nats::aux::validate_exact_subject;

pub struct NatsWorkSource {
    consumer: async_nats::jetstream::consumer::PullConsumer,
    jetstream: async_nats::jetstream::Context,
    expected_subject: String,
    system_id: String,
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
        system_id: impl Into<String>,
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
            system_id: system_id.into(),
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
            if let Err(error) = envelope.validate_for(&self.system_id, &self.tram_id) {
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
