//! Authenticated access to VGate's current component selection.

use std::{collections::BTreeMap, time::Duration};

use anyhow::Context;
use valle_core::releases::ComponentRelease;

/// VGate's current selection: one active signed release per component.
pub type ComponentReleases = BTreeMap<String, ComponentRelease>;

#[derive(Clone)]
pub struct VgateClient {
    client: reqwest::Client,
    component_map_url: reqwest::Url,
    token: String,
}

impl VgateClient {
    pub fn from_env() -> anyhow::Result<Self> {
        let endpoint =
            std::env::var("VAPI_VGATE_ENDPOINT").context("VAPI_VGATE_ENDPOINT is required")?;
        let token = std::env::var("VAPI_VGATE_TOKEN").context("VAPI_VGATE_TOKEN is required")?;
        anyhow::ensure!(!token.trim().is_empty(), "VAPI_VGATE_TOKEN cannot be empty");

        let endpoint = endpoint.trim_end_matches('/');
        let component_map_url = if endpoint.ends_with("/v1/component-map") {
            reqwest::Url::parse(endpoint)
        } else {
            reqwest::Url::parse(&format!("{endpoint}/v1/component-map"))
        }
        .context("VAPI_VGATE_ENDPOINT is not a valid URL")?;

        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(5))
            .build()
            .context("could not build VGate HTTP client")?;

        Ok(Self {
            client,
            component_map_url,
            token,
        })
    }

    pub async fn get_component_map(&self) -> anyhow::Result<ComponentReleases> {
        let response = self
            .client
            .get(self.component_map_url.clone())
            .bearer_auth(&self.token)
            .send()
            .await
            .context("VGate component-map request failed")?
            .error_for_status()
            .context("VGate rejected the component-map request")?;
        let components: ComponentReleases = response
            .json()
            .await
            .context("VGate returned an invalid component map")?;

        for (component_id, release) in &components {
            anyhow::ensure!(
                component_id == &release.component_id,
                "VGate component-map key does not match its release"
            );
            release
                .validate()
                .context("VGate returned an invalid component release")?;
        }
        Ok(components)
    }
}
