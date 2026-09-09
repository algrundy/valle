//! Dead-letter publication for malformed or permanently invalid runtime
//! events: bad subject shape, undeserializable payload, or an envelope that
//! fails its own contract validation.
//!
//! A business-level rejection (unknown deployment, plan-digest mismatch, a
//! stopped deployment's late event) is *not* dead-lettered: those are
//! well-formed, expected messages that `apply_runtime_event` already
//! records with a rejection reason, and are simply acknowledged.

use chrono::Utc;
use serde::Serialize;
use valle_core::runtime_status::RUNTIME_EVENTS_DEAD_LETTER_SUBJECT;

#[derive(Debug, Clone, Serialize)]
struct RuntimeEventDeadLetter<'a> {
    schema_version: Option<u32>,
    original_subject: &'a str,
    #[serde(with = "serde_bytes_as_base64")]
    original_payload: &'a [u8],
    reason: &'a str,
    failed_at_unix_ms: u64,
}

/// Publishes one dead-letter record and awaits its JetStream acknowledgement
/// before returning, so a caller only terminates the original message once
/// the dead letter is durably recorded.
pub async fn publish_dead_letter(
    jetstream: &async_nats::jetstream::Context,
    original_subject: &str,
    original_payload: &[u8],
    schema_version: Option<u32>,
    reason: &str,
) -> anyhow::Result<()> {
    let record = RuntimeEventDeadLetter {
        schema_version,
        original_subject,
        original_payload,
        reason,
        failed_at_unix_ms: Utc::now().timestamp_millis().max(0) as u64,
    };
    let payload = serde_json::to_vec(&record)?;
    jetstream
        .publish(RUNTIME_EVENTS_DEAD_LETTER_SUBJECT, payload.into())
        .await
        .map_err(|error| anyhow::anyhow!("could not publish dead letter: {error}"))?
        .await
        .map_err(|error| {
            anyhow::anyhow!("dead letter publication was not acknowledged: {error}")
        })?;
    Ok(())
}

/// Keeps the dead-letter record human-inspectable (base64 text) rather than
/// forcing every consumer of the DLQ stream to handle raw JSON byte arrays.
mod serde_bytes_as_base64 {
    use base64::Engine as _;
    use serde::Serializer;

    pub fn serialize<S: Serializer>(bytes: &&[u8], serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&base64::engine::general_purpose::STANDARD.encode(bytes))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dead_letter_record_serializes_with_readable_payload() {
        let record = RuntimeEventDeadLetter {
            schema_version: Some(1),
            original_subject: "valle.runtime.events.dep-1.extract",
            original_payload: b"not json",
            reason: "could not deserialize envelope",
            failed_at_unix_ms: 1_700_000_000_000,
        };
        let value = serde_json::to_value(&record).unwrap();
        assert_eq!(
            value["original_subject"],
            "valle.runtime.events.dep-1.extract"
        );
        assert_eq!(value["reason"], "could not deserialize envelope");
        assert_eq!(value["schema_version"], 1);
        assert!(value["original_payload"].as_str().is_some());
    }
}
