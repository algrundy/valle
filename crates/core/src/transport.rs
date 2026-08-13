use async_trait::async_trait;

use crate::{jobs::Job, runtime::ComponentOutput};

#[derive(Debug, Clone)]
pub struct Delivery {
    pub token: String,
    pub job: Job,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FailureDisposition {
    Retry,
    DeadLetter,
}

#[async_trait]
pub trait WorkSource: Send + Sync {
    async fn receive(&self) -> anyhow::Result<Option<Delivery>>;
    async fn acknowledge(&self, token: &str) -> anyhow::Result<()>;
    async fn fail(
        &self,
        token: &str,
        disposition: FailureDisposition,
        reason: &str,
    ) -> anyhow::Result<()>;
}

#[async_trait]
pub trait ResultPublisher: Send + Sync {
    async fn publish(&self, job: &Job, outputs: &[ComponentOutput]) -> anyhow::Result<()>;
}
