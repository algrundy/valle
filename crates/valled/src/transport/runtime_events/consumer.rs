//! Durable pull-consumer loop that turns NATS JetStream `RuntimeEventEnvelope`
//! messages into PostgreSQL projections.
//!
//! Every message is: subject-validated, deserialized, envelope-validated,
//! cross-checked against its subject, applied transactionally, and only then
//! acknowledged. Malformed or permanently invalid payloads are dead-lettered
//! and then acknowledged (so they are not redelivered forever); transient
//! database or NATS failures are NAK'd for redelivery. No database
//! transaction is ever held open while talking to NATS.

use std::time::Duration;

use futures_util::StreamExt as _;
use valle_core::runtime_status::{RuntimeEventEnvelope, RuntimeEventKind};

use crate::{
    data::pgsql::{pgpieces::runtime_events::RuntimeEventOutcome, postgres::PostgresRepository},
    transport::runtime_events::{
        dead_letter::publish_dead_letter,
        deadlines::{DeadlineMonitor, InstanceKey},
    },
};

const NAK_DELAY: Duration = Duration::from_secs(2);

pub struct RuntimeEventConsumer {
    consumer: async_nats::jetstream::consumer::PullConsumer,
    jetstream: async_nats::jetstream::Context,
    repository: PostgresRepository,
    deadlines: std::sync::Arc<DeadlineMonitor>,
}

impl RuntimeEventConsumer {
    pub fn new(
        consumer: async_nats::jetstream::consumer::PullConsumer,
        jetstream: async_nats::jetstream::Context,
        repository: PostgresRepository,
        deadlines: std::sync::Arc<DeadlineMonitor>,
    ) -> Self {
        Self {
            consumer,
            jetstream,
            repository,
            deadlines,
        }
    }

    /// Runs until `shutdown` reports true. In-flight message handling is
    /// always allowed to finish (its database projection commits, and it is
    /// ACK'd or NAK'd) before this returns: ordinary shutdown must not
    /// abandon a projection that is already partway through.
    pub async fn run(
        &self,
        mut shutdown: tokio::sync::watch::Receiver<bool>,
    ) -> anyhow::Result<()> {
        let mut messages = self.consumer.messages().await?;
        loop {
            tokio::select! {
                message = messages.next() => {
                    let Some(message) = message else { break; };
                    match message {
                        Ok(message) => self.handle(message).await,
                        Err(error) => {
                            tracing::warn!(%error, "runtime event pull consumer stream error");
                        }
                    }
                }
                changed = shutdown.changed() => {
                    if changed.is_err() || *shutdown.borrow() { break; }
                }
            }
        }
        Ok(())
    }

    async fn handle(&self, message: async_nats::jetstream::Message) {
        let subject = message.subject.to_string();
        let payload = message.payload.to_vec();

        match self.process(&subject, &payload).await {
            Handled::Applied => {
                if let Err(error) = message.ack().await {
                    tracing::warn!(%error, subject = %subject, "could not ack applied runtime event");
                }
            }
            Handled::DeadLettered => {
                if let Err(error) = message.ack().await {
                    tracing::warn!(%error, subject = %subject, "could not ack dead-lettered runtime event");
                }
            }
            Handled::Transient(reason) => {
                tracing::warn!(
                    subject = %subject,
                    reason = %reason,
                    "transient failure applying runtime event; nacking for redelivery"
                );
                if let Err(error) = message
                    .ack_with(async_nats::jetstream::AckKind::Nak(Some(NAK_DELAY)))
                    .await
                {
                    tracing::warn!(%error, subject = %subject, "could not nak runtime event");
                }
            }
        }
    }

    async fn process(&self, subject: &str, payload: &[u8]) -> Handled {
        if let Err(reason) = validate_subject_shape(subject) {
            return self.dead_letter(subject, payload, None, &reason).await;
        }

        let envelope = match serde_json::from_slice::<RuntimeEventEnvelope>(payload) {
            Ok(envelope) => envelope,
            Err(error) => {
                return self
                    .dead_letter(
                        subject,
                        payload,
                        None,
                        &format!("could not deserialize envelope: {error}"),
                    )
                    .await;
            }
        };

        if let Err(error) = envelope.validate() {
            return self
                .dead_letter(
                    subject,
                    payload,
                    Some(envelope.schema_version),
                    &format!("envelope failed validation: {error}"),
                )
                .await;
        }

        if envelope.subject() != subject {
            return self
                .dead_letter(
                    subject,
                    payload,
                    Some(envelope.schema_version),
                    &format!(
                        "subject `{subject}` does not match envelope subject `{}`",
                        envelope.subject()
                    ),
                )
                .await;
        }

        match self.repository.apply_runtime_event(&envelope).await {
            Ok(outcome) => {
                self.update_deadlines(&envelope, &outcome).await;
                log_outcome(&envelope, &outcome);
                Handled::Applied
            }
            Err(error) => Handled::Transient(error.to_string()),
        }
    }

    async fn update_deadlines(
        &self,
        envelope: &RuntimeEventEnvelope,
        outcome: &RuntimeEventOutcome,
    ) {
        if !matches!(outcome, RuntimeEventOutcome::Applied { .. }) {
            return;
        }
        let Ok(deployment_id) = uuid::Uuid::parse_str(&envelope.deployment_id) else {
            return;
        };
        let key = InstanceKey {
            deployment_id,
            runner_id: envelope.runner_id.clone(),
            instance_id: envelope.instance.instance_id.clone(),
        };
        let Some(occurred_at) = chrono::DateTime::<chrono::Utc>::from_timestamp_millis(
            envelope.occurred_unix_ms as i64,
        ) else {
            return;
        };
        match &envelope.event {
            RuntimeEventKind::Started | RuntimeEventKind::Ready | RuntimeEventKind::Heartbeat => {
                self.deadlines
                    .refresh(key, envelope.sequence as i64, occurred_at)
                    .await;
            }
            RuntimeEventKind::Stopped | RuntimeEventKind::Failed { .. } => {
                self.deadlines.remove(&key).await;
            }
            RuntimeEventKind::Stopping => {}
        }
    }

    async fn dead_letter(
        &self,
        subject: &str,
        payload: &[u8],
        schema_version: Option<u32>,
        reason: &str,
    ) -> Handled {
        tracing::warn!(subject = %subject, reason = %reason, "dead-lettering malformed runtime event");
        match publish_dead_letter(&self.jetstream, subject, payload, schema_version, reason).await {
            Ok(()) => Handled::DeadLettered,
            Err(error) => Handled::Transient(format!("could not publish dead letter: {error}")),
        }
    }
}

enum Handled {
    Applied,
    DeadLettered,
    Transient(String),
}

/// Confirms the subject has the expected shape
/// (`valle.runtime.events.<deployment-id>.<runner-id>`) before the payload is
/// even parsed. The payload remains authoritative; this only rules out
/// obviously wrong routing.
fn validate_subject_shape(subject: &str) -> Result<(), String> {
    let tokens: Vec<&str> = subject.split('.').collect();
    if tokens.len() != 5 || tokens[0] != "valle" || tokens[1] != "runtime" || tokens[2] != "events"
    {
        return Err(format!(
            "unexpected runtime event subject shape `{subject}`"
        ));
    }
    if tokens[3].is_empty() || tokens[4].is_empty() {
        return Err(format!(
            "runtime event subject `{subject}` has empty tokens"
        ));
    }
    Ok(())
}

fn log_outcome(envelope: &RuntimeEventEnvelope, outcome: &RuntimeEventOutcome) {
    match outcome {
        RuntimeEventOutcome::Applied {
            runner_status,
            deployment_status,
        } => {
            tracing::debug!(
                deployment_id = %envelope.deployment_id,
                runner_id = %envelope.runner_id,
                instance_id = %envelope.instance.instance_id,
                sequence = envelope.sequence,
                %runner_status,
                %deployment_status,
                "applied runtime event"
            );
        }
        RuntimeEventOutcome::DuplicateEvent => {
            tracing::debug!(event_id = %envelope.event_id, "duplicate runtime event acknowledged as a no-op");
        }
        RuntimeEventOutcome::StaleSequence => {
            tracing::debug!(
                deployment_id = %envelope.deployment_id,
                instance_id = %envelope.instance.instance_id,
                sequence = envelope.sequence,
                "out-of-order runtime event sequence ignored"
            );
        }
        RuntimeEventOutcome::Rejected(reason) => {
            tracing::warn!(
                deployment_id = %envelope.deployment_id,
                event_id = %envelope.event_id,
                %reason,
                "runtime event rejected as permanently invalid; acknowledged without projecting"
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_well_formed_subject() {
        assert!(validate_subject_shape("valle.runtime.events.dep-1.extract").is_ok());
    }

    #[test]
    fn rejects_wrong_token_count() {
        assert!(validate_subject_shape("valle.runtime.events.dep-1").is_err());
        assert!(validate_subject_shape("valle.runtime.events.dep-1.extract.extra").is_err());
    }

    #[test]
    fn rejects_wrong_prefix() {
        assert!(validate_subject_shape("valle.audit.events.dep-1.extract").is_err());
    }

    #[test]
    fn rejects_empty_tokens() {
        assert!(validate_subject_shape("valle.runtime.events..extract").is_err());
        assert!(validate_subject_shape("valle.runtime.events.dep-1.").is_err());
    }
}
