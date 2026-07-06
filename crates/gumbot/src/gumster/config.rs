use std::time::Duration;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GumsterConfig {
    pub bind_addr: String,
    pub flow_worker_url: String,
    pub capture_core_url: String,
    pub nats_url: Option<String>,
    pub global_concurrency: usize,
    pub per_host_concurrency: usize,
    pub per_host_delay_ms: u64,
    pub default_timeout_ms: u64,
}

impl Default for GumsterConfig {
    fn default() -> Self {
        Self {
            bind_addr: "0.0.0.0:7790".to_string(),
            flow_worker_url: "http://flow-worker:7780/flow".to_string(),
            capture_core_url: "http://capture-core:7780/capture".to_string(),
            nats_url: Some("nats://nats:4222".to_string()),
            global_concurrency: 2,
            per_host_concurrency: 1,
            per_host_delay_ms: 2_500,
            default_timeout_ms: 120_000,
        }
    }
}

impl GumsterConfig {
    pub fn per_host_delay(&self) -> Duration {
        Duration::from_millis(self.per_host_delay_ms)
    }
}
