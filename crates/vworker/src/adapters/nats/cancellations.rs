//! The worker side of job cancellation (see `valle_core::cancellation`).

use std::time::Duration;

use async_trait::async_trait;
use futures_util::StreamExt;
use tokio::sync::OnceCell;
use valle_core::cancellation::{
    JOB_CANCELLATION_BUCKET, JOB_CANCELLATION_RETENTION_SECONDS, JobCancellation,
    cancellation_key,
};

#[async_trait]
pub trait JobCancellations: Send + Sync {
    /// The cancellation recorded for a job, if any.
    async fn check(&self, job_id: &str) -> anyhow::Result<Option<JobCancellation>>;

    /// Resolves once a cancellation is recorded. It never resolves because
    /// the transport failed: a job that cannot hear about cancellation is
    /// still bounded by its deadline and the binding's timeout.
    async fn wait(&self, job_id: &str) -> JobCancellation;
}

/// For runners and tests that have no cancellation channel.
pub struct NoCancellations;

#[async_trait]
impl JobCancellations for NoCancellations {
    async fn check(&self, _job_id: &str) -> anyhow::Result<Option<JobCancellation>> {
        Ok(None)
    }

    async fn wait(&self, _job_id: &str) -> JobCancellation {
        std::future::pending().await
    }
}

pub struct NatsJobCancellations {
    jetstream: async_nats::jetstream::Context,
    store: OnceCell<async_nats::jetstream::kv::Store>,
}

impl NatsJobCancellations {
    pub fn new(jetstream: async_nats::jetstream::Context) -> Self {
        Self {
            jetstream,
            store: OnceCell::new(),
        }
    }

    async fn store(&self) -> anyhow::Result<&async_nats::jetstream::kv::Store> {
        self.store
            .get_or_try_init(|| async {
                if let Ok(store) = self.jetstream.get_key_value(JOB_CANCELLATION_BUCKET).await {
                    return Ok(store);
                }
                self.jetstream
                    .create_key_value(async_nats::jetstream::kv::Config {
                        bucket: JOB_CANCELLATION_BUCKET.into(),
                        description: "Valle job cancellations".into(),
                        history: 1,
                        max_age: Duration::from_secs(JOB_CANCELLATION_RETENTION_SECONDS),
                        ..Default::default()
                    })
                    .await
                    .map_err(|error| anyhow::anyhow!("job cancellation bucket: {error}"))
            })
            .await
    }

    async fn watch_once(&self, job_id: &str) -> anyhow::Result<Option<JobCancellation>> {
        let store = self.store().await?;
        let mut watch = store
            .watch_with_history(cancellation_key(job_id))
            .await
            .map_err(|error| anyhow::anyhow!(error.to_string()))?;
        while let Some(entry) = watch.next().await {
            let entry = entry.map_err(|error| anyhow::anyhow!(error.to_string()))?;
            if entry.operation == async_nats::jetstream::kv::Operation::Put
                && let Some(cancellation) = decode(job_id, &entry.value)
            {
                return Ok(Some(cancellation));
            }
        }
        Ok(None)
    }
}

#[async_trait]
impl JobCancellations for NatsJobCancellations {
    async fn check(&self, job_id: &str) -> anyhow::Result<Option<JobCancellation>> {
        let store = self.store().await?;
        let value = store
            .get(cancellation_key(job_id))
            .await
            .map_err(|error| anyhow::anyhow!(error.to_string()))?;
        Ok(value.and_then(|bytes| decode(job_id, &bytes)))
    }

    async fn wait(&self, job_id: &str) -> JobCancellation {
        let mut backoff = Duration::from_millis(250);
        loop {
            match self.watch_once(job_id).await {
                Ok(Some(cancellation)) => return cancellation,
                Ok(None) => {}
                Err(error) => tracing::warn!(%error, job_id, "cancellation watch interrupted"),
            }
            tokio::time::sleep(backoff).await;
            backoff = (backoff * 2).min(Duration::from_secs(5));
        }
    }
}

/// A record for another job (a hash collision, or a malformed write) is not
/// a reason to stop this one.
fn decode(job_id: &str, bytes: &[u8]) -> Option<JobCancellation> {
    serde_json::from_slice::<JobCancellation>(bytes)
        .ok()
        .filter(|cancellation| cancellation.job_id == job_id)
}
