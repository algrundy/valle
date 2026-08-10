use serde::{Deserialize, Serialize};

#[derive(Debug, Clone)]
pub struct VirgildClient {
    base_url: String,
    http: reqwest::blocking::Client,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BlobRef {
    pub bucket: String,
    pub key: String,
    pub blake3: String,
    pub size_bytes: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PublishedSubsystem {
    pub subsystem_id: String,
    pub source: BlobRef,
    pub manifest: BlobRef,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeploymentRequested {
    pub deployment_id: String,
    pub manifest: BlobRef,
    pub tenant_id: String,
    pub target_cohort: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Topology {
    pub nodes: Vec<TopologyNode>,
    pub edges: Vec<TopologyEdge>,
    pub resources: Vec<ResourceOwner>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TopologyNode {
    pub id: String,
    pub kind: String,
    pub detail: serde_json::Value,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TopologyEdge {
    pub contract: String,
    pub producer: String,
    pub consumer: String,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResourceOwner {
    pub resource: String,
    pub owner_id: String,
    pub owner_kind: String,
}

impl VirgildClient {
    pub fn new(base_url: impl Into<String>) -> anyhow::Result<Self> {
        let base_url = base_url.into().trim_end_matches('/').to_owned();
        anyhow::ensure!(
            base_url.starts_with("http://") || base_url.starts_with("https://"),
            "DEVIR_VIRGILD_URL must be an HTTP URL"
        );
        Ok(Self {
            base_url,
            http: reqwest::blocking::Client::builder().build()?,
        })
    }

    pub fn publish(&self, source: &str) -> anyhow::Result<PublishedSubsystem> {
        self.response(
            self.http
                .post(format!("{}/v1/development/subsystems", self.base_url))
                .header("content-type", "text/plain; charset=utf-8")
                .body(source.to_owned())
                .send()?,
        )
    }

    pub fn deploy(
        &self,
        manifest_digest: &str,
        tenant_id: &str,
        target_cohort: &str,
    ) -> anyhow::Result<DeploymentRequested> {
        self.response(
            self.http
                .post(format!("{}/v1/development/deployments", self.base_url))
                .json(&serde_json::json!({
                    "manifest_digest": manifest_digest,
                    "tenant_id": tenant_id,
                    "target_cohort": target_cohort,
                }))
                .send()?,
        )
    }

    pub fn topology(&self, manifest_digest: &str) -> anyhow::Result<Topology> {
        self.response(
            self.http
                .get(format!(
                    "{}/v1/development/topology/{}",
                    self.base_url, manifest_digest
                ))
                .send()?,
        )
    }

    fn response<T: serde::de::DeserializeOwned>(
        &self,
        response: reqwest::blocking::Response,
    ) -> anyhow::Result<T> {
        let status = response.status();
        let bytes = response.bytes()?;
        anyhow::ensure!(
            status.is_success(),
            "virgild returned {status}: {}",
            String::from_utf8_lossy(&bytes)
        );
        Ok(serde_json::from_slice(&bytes)?)
    }
}
