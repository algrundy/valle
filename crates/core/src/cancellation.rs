//! Cancellation of an admitted job, from Valled to the Vworker running it.
//!
//! Valled records a cancellation under the job's key in one JetStream
//! key-value bucket. A Vworker checks the key before it invokes anything and
//! watches it while the job runs; on a record it abandons the invocation
//! (which for a native service closes the request, and the service stops its
//! work) and dead-letters the delivery with [`CANCELLED_REASON_PREFIX`].
//! The record outlives worker restarts, so a redelivered job is refused too.

use serde::{Deserialize, Serialize};

pub const JOB_CANCELLATION_BUCKET: &str = "VALLE_JOB_CANCELLATIONS";
pub const JOB_CANCELLATION_SCHEMA_VERSION: u32 = 1;
/// Kept long enough to cover every redelivery of a cancelled job.
pub const JOB_CANCELLATION_RETENTION_SECONDS: u64 = 7 * 24 * 60 * 60;
/// Dead-letter reasons for cancelled jobs start with this text.
pub const CANCELLED_REASON_PREFIX: &str = "job cancelled:";
/// Dead-letter reasons for jobs whose execution deadline passed.
pub const DEADLINE_REASON_PREFIX: &str = "job deadline exceeded:";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CancellationCause {
    /// An operator asked for the work to stop.
    Requested,
    /// The owning mission's deadline passed.
    Deadline,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct JobCancellation {
    pub schema_version: u32,
    pub job_id: String,
    pub cause: CancellationCause,
    pub requested_unix_ms: u64,
}

/// The bucket key for a job. Job ids are opaque text; hashing them gives a
/// fixed-length key inside the KV key alphabet.
pub fn cancellation_key(job_id: &str) -> String {
    format!("job.{}", &blake3::hash(job_id.as_bytes()).to_hex()[..40])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_are_stable_and_inside_the_kv_alphabet() {
        let key = cancellation_key("vux-exec-1:job/with spaces");
        assert_eq!(key, cancellation_key("vux-exec-1:job/with spaces"));
        assert_ne!(key, cancellation_key("another"));
        assert!(key.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'.'));
    }
}
