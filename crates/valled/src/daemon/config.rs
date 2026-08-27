use std::time::Duration;

#[derive(Debug, Clone)]
pub struct VDaemonConfig {
    pub poll_interval: Duration,
    pub claim_batch_size: i64,
}

impl Default for VDaemonConfig {
    fn default() -> Self {
        Self {
            poll_interval: Duration::from_secs(5),
            claim_batch_size: 32,
        }
    }
}
