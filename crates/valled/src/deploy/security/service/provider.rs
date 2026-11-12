use std::sync::Arc;

use uuid::Uuid;
use valle_core::security::{EnvelopeContext, SealedResourceEnvelope, now_unix_ms};

use crate::{
    deploy::security::{
        aux::{require_resource_coverage, sealed_plaintext, validate_key, validate_resource},
        proto::{
            AsyncEnvelopeEncryptor, RecipientKeyProvider, ServiceIdentity, ServiceResourceProvider,
        },
    },
    proto::deploy::DeploymentPlan,
};

/// Connects secret lookup, recipient selection, encryption, and deployment
/// configuration. Any provider or encryption error aborts deployment before
/// Valled publishes or stages the candidate.
pub struct ServiceSecurity {
    resources: Arc<dyn ServiceResourceProvider>,
    keys: Arc<dyn RecipientKeyProvider>,
    encryptor: Arc<dyn AsyncEnvelopeEncryptor>,
}

impl ServiceSecurity {
    pub fn new(
        resources: Arc<dyn ServiceResourceProvider>,
        keys: Arc<dyn RecipientKeyProvider>,
        encryptor: Arc<dyn AsyncEnvelopeEncryptor>,
    ) -> Self {
        Self {
            resources,
            keys,
            encryptor,
        }
    }

    pub async fn configure(&self, deployments: &mut [DeploymentPlan]) -> anyhow::Result<()> {
        for deployment in deployments {
            for runner in &mut deployment.runners {
                let Some(service_config) = runner.service.as_mut() else {
                    continue;
                };
                service_config.validate_for(
                    deployment.deployment_id,
                    &deployment.world_id,
                    &runner.plan.tram_id,
                )?;
                let binding =
                    runner.plan.bindings.first().ok_or_else(|| {
                        anyhow::anyhow!("service runner has no component binding")
                    })?;
                let identity = ServiceIdentity {
                    deployment_id: deployment.deployment_id,
                    world_id: deployment.world_id.clone(),
                    runner_id: runner.plan.tram_id.clone(),
                    service_id: service_config.service_id.clone(),
                    component_id: binding.component_id.as_str().to_owned(),
                    component_version: binding.version.as_ref().map(|value| value.as_str().into()),
                };
                let mut resources = self.resources.resources_for(&identity).await?;
                resources.sort_by(|left, right| left.resource_alias.cmp(&right.resource_alias));
                let resources = crate::deploy::security::aux::select_referenced_resources(
                    resources,
                    service_config,
                    &identity,
                )?;

                // A descriptor states the connection families it knows how to
                // consume. If the provider cannot cover them, this revision is
                // not deployable — and saying so here, before anything is
                // published, is the whole point. A Vwriter that requires MinIO
                // must never become a "healthy candidate" with an empty
                // resource directory: it would pass every probe and fail on
                // the first write.
                require_resource_coverage(service_config, &identity, &resources)?;

                if resources.is_empty() {
                    service_config.sealed_resources.clear();
                    continue;
                }
                let recipient = self.keys.recipient_for(&identity).await?;
                validate_key(&recipient)?;

                let mut envelopes = Vec::with_capacity(resources.len());
                for resource in resources {
                    validate_resource(&resource)?;
                    let created_unix_ms = now_unix_ms()?;
                    let context = EnvelopeContext {
                        envelope_id: Uuid::now_v7(),
                        deployment_id: identity.deployment_id,
                        world_id: identity.world_id.clone(),
                        runner_id: identity.runner_id.clone(),
                        service_id: identity.service_id.clone(),
                        resource_alias: resource.resource_alias,
                        resource_id: resource.resource_id,
                        credential_version: resource.credential_version,
                        recipient_key_id: recipient.key_id.clone(),
                        created_unix_ms,
                        expires_unix_ms: resource.expires_unix_ms,
                    };
                    let plaintext = sealed_plaintext(&context, resource.secret)?;
                    let encrypted = self.encryptor.encrypt(recipient.clone(), plaintext).await?;
                    anyhow::ensure!(
                        encrypted.algorithm == recipient.algorithm,
                        "envelope encryptor returned an unexpected algorithm"
                    );
                    envelopes.push(SealedResourceEnvelope::new(
                        encrypted.algorithm,
                        context,
                        &encrypted.bytes,
                    )?);
                }
                service_config.sealed_resources = envelopes;
                service_config.validate_for(
                    deployment.deployment_id,
                    &deployment.world_id,
                    &runner.plan.tram_id,
                )?;
            }
        }
        Ok(())
    }
}
