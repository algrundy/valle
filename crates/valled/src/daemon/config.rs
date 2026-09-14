use std::time::Duration;

#[derive(Debug, Clone)]
pub struct VDaemonConfig {
    /// Fallback wake interval for submission draining. Runtime status no
    /// longer rides this channel: it arrives through the event-driven NATS
    /// consumer in `crate::transport::runtime_events`, which runs on its own
    /// task and is not paced by this interval.
    pub submission_recovery_interval: Duration,
    /// How often the runtime controller converges the attached actuator onto
    /// recorded desired state. `None` disables automatic reconciliation for
    /// isolated tests and for a daemon attached to no actuator at all.
    pub reconciliation_interval: Option<Duration>,
    pub claim_batch_size: i64,
    /// How long a staged candidate may take to prove itself healthy before
    /// `actuate_and_verify` gives up and the candidate is aborted.
    pub activation_timeout: Duration,
}

impl Default for VDaemonConfig {
    fn default() -> Self {
        Self {
            submission_recovery_interval: Duration::from_secs(5),
            reconciliation_interval: Some(Duration::from_secs(30)),
            claim_batch_size: 32,
            activation_timeout: Duration::from_secs(60),
        }
    }
}
