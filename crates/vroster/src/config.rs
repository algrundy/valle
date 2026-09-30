use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Route {
    /// An operator-pinned JetStream subject; targets cannot override it.
    pub subject: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RosterSettings {
    pub schema_version: u32,
    pub deployment_id: Uuid,
    pub namespace: String,
    pub routes: BTreeMap<String, Route>,
    pub batch_size: u32,
    pub poll_interval_seconds: u64,
}

pub type RosterConfig = RosterSettings;

impl RosterSettings {
    pub fn validate(&self) -> Result<()> {
        ensure!(self.schema_version == 1, "unsupported roster config schema");
        ensure!(valid_identifier(&self.namespace), "invalid namespace");
        ensure!(!self.routes.is_empty(), "at least one route is required");
        ensure!(
            (1..=100).contains(&self.batch_size),
            "batch_size must be 1..=100"
        );
        ensure!(
            (1..=3600).contains(&self.poll_interval_seconds),
            "poll_interval_seconds must be 1..=3600"
        );
        let mut subjects = BTreeSet::new();
        for (id, route) in &self.routes {
            ensure!(valid_identifier(id), "invalid route_id");
            ensure!(
                valid_subject(&route.subject),
                "invalid subject for route {id}"
            );
            ensure!(
                subjects.insert(&route.subject),
                "routes must have distinct subjects"
            );
        }
        Ok(())
    }
}

fn valid_identifier(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

fn valid_subject(subject: &str) -> bool {
    !subject.is_empty() && subject.len() <= 255 && subject.split('.').all(valid_identifier)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn config_pins_distinct_exact_subjects() {
        let mut config: RosterConfig =
            serde_json::from_str(include_str!("../examples/config.json")).unwrap();
        config.validate().unwrap();
        config.routes.get_mut("solana-discovery").unwrap().subject = "work.*".into();
        assert!(config.validate().is_err());
    }
}
