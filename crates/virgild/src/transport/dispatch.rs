use std::time::Duration;

use uuid::Uuid;

use crate::{data::pgsql::postgres::PostgresRepository, proto::error::ControlPlaneError};

/// Internal-only relay. NATS credentials remain inside virgild; vgate and
/// public-facing services only write admitted commands to PostgreSQL.
pub struct OutboxRelay {
    repository: PostgresRepository,
    context: async_nats::jetstream::Context,
    worker_id: Uuid,
    batch_size: i64,
}

impl OutboxRelay {
    pub fn new(
        repository: PostgresRepository,
        client: async_nats::Client,
        batch_size: i64,
    ) -> Result<Self, ControlPlaneError> {
        if batch_size <= 0 {
            return Err(ControlPlaneError::Invalid(
                "outbox batch size must be positive".into(),
            ));
        }
        Ok(Self {
            repository,
            context: async_nats::jetstream::new(client),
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
            let payload = serde_json::to_vec(&message.payload)?;
            let mut headers = async_nats::HeaderMap::new();
            headers.insert("Nats-Msg-Id", message.id.to_string());
            let result = async {
                self.context
                    .publish_with_headers(message.subject.clone(), headers, payload.into())
                    .await
                    .map_err(|error| ControlPlaneError::Publication(error.to_string()))?
                    .await
                    .map_err(|error| ControlPlaneError::Publication(error.to_string()))?;
                Ok::<_, ControlPlaneError>(())
            }
            .await;
            match result {
                Ok(()) => self.repository.mark_published(message.id).await?,
                Err(error) => {
                    self.repository
                        .release_claim(message.id, &error.to_string())
                        .await?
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
