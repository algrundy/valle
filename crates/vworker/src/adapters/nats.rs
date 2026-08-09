use async_trait::async_trait;
use virgil_core::audit::{AuditEvent, AuditSink};

/// JetStream audit publication. `record` returns only after the server ACK,
/// which is the durability boundary required by `AuditFailurePolicy::Required`.
pub struct NatsAuditSink {
    jetstream: async_nats::jetstream::Context,
    subject: String,
}

impl NatsAuditSink {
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
impl AuditSink for NatsAuditSink {
    async fn record(&self, event: &AuditEvent) -> anyhow::Result<()> {
        let payload = serde_json::to_vec(event)?;
        self.jetstream
            .publish(self.subject.clone(), payload.into())
            .await?
            .await?;
        Ok(())
    }
}

/// Transport holder awaiting the canonical `ResolvedJob` delivery envelope.
/// Keeping this unimplemented prevents accidental ACK behavior from becoming
/// protocol merely because it compiled first.
pub struct NatsWorkSource {
    pub consumer: async_nats::jetstream::consumer::PullConsumer,
    pub dead_letter_subject: String,
}

/// Transport holder awaiting the canonical result envelope. Outputs contain
/// bytes today; the envelope must decide whether those bytes are inline or
/// first materialized into MinIO object references.
pub struct NatsResultPublisher {
    pub jetstream: async_nats::jetstream::Context,
    pub subject: String,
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
