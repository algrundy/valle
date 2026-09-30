use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

pub const MAX_TARGET_PAYLOAD_BYTES: usize = 4096;

/// One target is stable across runs. A route and key identify it inside a namespace.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TargetInput {
    pub route_id: String,
    pub target_key: String,
    pub payload: Value,
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// Omitted means due now. Disable the target to stop future dispatch.
    pub next_due_at: Option<DateTime<Utc>>,
    /// Null is a one-shot target. Repeating targets become due this long after claim.
    pub repeat_every_seconds: Option<i64>,
}

fn default_true() -> bool {
    true
}

impl TargetInput {
    pub fn validate(&self) -> anyhow::Result<()> {
        anyhow::ensure!(!self.route_id.is_empty(), "route_id is required");
        anyhow::ensure!(
            !self.target_key.is_empty() && self.target_key.len() <= 512,
            "target_key must be 1..=512 bytes"
        );
        anyhow::ensure!(self.payload.is_object(), "payload must be a JSON object");
        anyhow::ensure!(
            serde_json::to_vec(&self.payload)?.len() <= MAX_TARGET_PAYLOAD_BYTES,
            "payload exceeds 4096 bytes"
        );
        if let Some(seconds) = self.repeat_every_seconds {
            anyhow::ensure!(
                (1..=315_360_000).contains(&seconds),
                "repeat_every_seconds must be 1..=315360000"
            );
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TargetJob {
    pub schema_version: u32,
    pub job_id: Uuid,
    pub deployment_id: Uuid,
    pub target_id: Uuid,
    pub generation: i64,
    pub route_id: String,
    pub target_key: String,
    pub payload: Value,
    pub scheduled_at: DateTime<Utc>,
}

#[derive(Debug, Serialize)]
pub struct TargetBatch {
    pub schema_version: u32,
    pub namespace: String,
    pub route_id: String,
    pub jobs: Vec<TargetJob>,
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn one_shot_and_recurring_inputs_are_valid() {
        let mut target: TargetInput = serde_json::from_value(serde_json::json!({
            "route_id":"solana-discovery", "target_key":"wallet-A", "payload":{"address":"wallet-A"}
        }))
        .unwrap();
        target.validate().unwrap();
        assert!(target.enabled);
        assert!(target.repeat_every_seconds.is_none());
        target.repeat_every_seconds = Some(0);
        assert!(target.validate().is_err());
    }
}
