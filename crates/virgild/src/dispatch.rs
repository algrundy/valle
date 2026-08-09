use std::{sync::Arc, time::Duration};

use async_trait::async_trait;
use bytes::Bytes;
use uuid::Uuid;

use crate::{ControlPlaneError, ControlPlaneRepository};

#[async_trait]
pub trait EventPublisher: Send + Sync {
    async fn publish(
        &self,
        subject: &str,
        message_id: Uuid,
        payload: Bytes,
    ) -> Result<(), ControlPlaneError>;
}

pub struct JetStreamPublisher {
    context: async_nats::jetstream::Context,
}

impl JetStreamPublisher {
    pub fn new(client: async_nats::Client) -> Self {
        Self {
            context: async_nats::jetstream::new(client),
        }
    }
}

#[async_trait]
impl EventPublisher for JetStreamPublisher {
    async fn publish(
        &self,
        subject: &str,
        message_id: Uuid,
        payload: Bytes,
    ) -> Result<(), ControlPlaneError> {
        let mut headers = async_nats::HeaderMap::new();
        headers.insert("Nats-Msg-Id", message_id.to_string());
        self.context
            .publish_with_headers(subject.to_owned(), headers, payload)
            .await
            .map_err(|error| ControlPlaneError::Publication(error.to_string()))?
            .await
            .map_err(|error| ControlPlaneError::Publication(error.to_string()))?;
        Ok(())
    }
}

pub struct OutboxRelay {
    repository: Arc<dyn ControlPlaneRepository>,
    publisher: Arc<dyn EventPublisher>,
    worker_id: Uuid,
    batch_size: i64,
}

impl OutboxRelay {
    pub fn new(
        repository: Arc<dyn ControlPlaneRepository>,
        publisher: Arc<dyn EventPublisher>,
        batch_size: i64,
    ) -> Result<Self, ControlPlaneError> {
        if batch_size <= 0 {
            return Err(ControlPlaneError::Invalid(
                "outbox batch size must be positive".to_owned(),
            ));
        }
        Ok(Self {
            repository,
            publisher,
            worker_id: Uuid::now_v7(),
            batch_size,
        })
    }

    pub async fn relay_once(&self) -> Result<usize, ControlPlaneError> {
        let messages = self
            .repository
            .claim_outbox(self.worker_id, self.batch_size)
            .await?;
        let count = messages.len();
        for message in messages {
            let payload = Bytes::from(serde_json::to_vec(&message.payload)?);
            match self
                .publisher
                .publish(&message.subject, message.id, payload)
                .await
            {
                Ok(()) => self.repository.mark_published(message.id).await?,
                Err(error) => {
                    self.repository
                        .release_claim(message.id, &error.to_string())
                        .await?;
                }
            }
        }
        Ok(count)
    }

    pub async fn run(&self, idle: Duration) -> Result<(), ControlPlaneError> {
        loop {
            if self.relay_once().await? == 0 {
                tokio::time::sleep(idle).await;
            }
        }
    }
}
