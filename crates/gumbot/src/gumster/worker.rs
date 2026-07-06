use anyhow::{Context, Result};
use reqwest::Client;
use serde_json::Value;

use super::job::FlowJob;

#[derive(Clone)]
pub struct FlowWorkerClient {
    client: Client,
    endpoint: String,
}

impl FlowWorkerClient {
    pub fn new(endpoint: impl Into<String>) -> Self {
        Self {
            client: Client::new(),
            endpoint: endpoint.into(),
        }
    }

    pub async fn run_flow(&self, job: &FlowJob) -> Result<Value> {
        let response = self
            .client
            .post(&self.endpoint)
            .json(job)
            .send()
            .await
            .with_context(|| format!("send flow job to {}", self.endpoint))?;

        let status = response.status();
        let body = response.text().await.context("read flow-worker response")?;

        if !status.is_success() {
            anyhow::bail!("flow-worker returned {status}: {body}");
        }

        serde_json::from_str(&body).context("decode flow-worker JSON response")
    }
}

use super::job::CaptureRequest;

#[derive(Clone)]
pub struct CaptureCoreClient {
    client: Client,
    endpoint: String,
}

impl CaptureCoreClient {
    pub fn new(endpoint: impl Into<String>) -> Self {
        Self {
            client: Client::new(),
            endpoint: endpoint.into(),
        }
    }

    pub async fn capture(&self, req: &CaptureRequest) -> Result<Value> {
        let response = self
            .client
            .post(&self.endpoint)
            .json(req)
            .send()
            .await
            .with_context(|| format!("send capture request to {}", self.endpoint))?;

        let status = response.status();
        let body = response
            .text()
            .await
            .context("read capture-core response")?;

        if !status.is_success() {
            anyhow::bail!("capture-core returned {status}: {body}");
        }

        serde_json::from_str(&body).context("decode capture-core JSON response")
    }
}
