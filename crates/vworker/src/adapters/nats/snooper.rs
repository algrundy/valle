use async_trait::async_trait;
use valle_core::audit::{AuditEvent, AuditSink};

use crate::adapters::nats::aux::validate_exact_subject;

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
