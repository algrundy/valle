//! Valled's deployment-planning half of the service-security contract.
//!
//! The wire types this builds on — [`SealedResourceEnvelope`] and friends —
//! live in [`valle_core::security`], because Vworker's init container must be
//! able to open exactly what Valled sealed without depending on Valled.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;
use valle_core::{
    plans::ComponentBinding,
    security::{SealedResourceEnvelope, now_unix_ms},
    services::NativeServiceDescriptor,
};

const SERVICE_SECURITY_SCHEMA_VERSION: u32 = 1;
const MAXIMUM_SEALED_RESOURCES: usize = 16;
const MAXIMUM_SERVICE_CIPHERTEXT_BYTES: usize = 64 * 1024;

/// Valled-owned runtime configuration for one resident Vworker service.
/// Ordinary component settings remain in the pinned binding. Only encrypted
/// resource material crosses this service-specific boundary.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VworkerServiceConfig {
    pub schema_version: u32,
    pub service_id: String,
    /// Immutable native executable and the generated, non-secret Sact
    /// configuration for this exact deployment revision. Older service plans
    /// deserialize without it, but a Kubernetes service pod cannot be rendered
    /// until Valled has resolved and attached it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub native: Option<NativeServiceRuntime>,
    #[serde(default)]
    pub sealed_resources: Vec<SealedResourceEnvelope>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NativeServiceRuntime {
    pub descriptor: NativeServiceDescriptor,
    pub configuration: Value,
}

impl VworkerServiceConfig {
    pub fn empty(service_id: impl Into<String>) -> Self {
        Self {
            schema_version: SERVICE_SECURITY_SCHEMA_VERSION,
            service_id: service_id.into(),
            native: None,
            sealed_resources: Vec::new(),
        }
    }

    pub fn attach_native(
        &mut self,
        descriptor: NativeServiceDescriptor,
        configuration: Value,
        binding: &ComponentBinding,
    ) -> anyhow::Result<()> {
        binding.authorize_native_service_descriptor(&descriptor)?;
        anyhow::ensure!(
            configuration.is_object(),
            "native service configuration must be a JSON object"
        );
        self.native = Some(NativeServiceRuntime {
            descriptor,
            configuration,
        });
        Ok(())
    }

    pub fn native_for(&self, binding: &ComponentBinding) -> anyhow::Result<&NativeServiceRuntime> {
        let native = self.native.as_ref().ok_or_else(|| {
            anyhow::anyhow!(
                "service runner `{}` has no resolved native service descriptor",
                self.service_id
            )
        })?;
        binding.authorize_native_service_descriptor(&native.descriptor)?;
        anyhow::ensure!(
            native.configuration.is_object(),
            "native service configuration must be a JSON object"
        );
        Ok(native)
    }

    pub fn validate_for(
        &self,
        deployment_id: Uuid,
        world_id: &str,
        runner_id: &str,
    ) -> anyhow::Result<()> {
        anyhow::ensure!(
            self.schema_version == SERVICE_SECURITY_SCHEMA_VERSION,
            "unsupported Vworker service configuration schema version `{}`",
            self.schema_version
        );
        validate_identifier("Vworker service id", &self.service_id)?;
        anyhow::ensure!(
            self.service_id == runner_id,
            "Vworker service id does not match its runner id"
        );
        anyhow::ensure!(
            self.sealed_resources.len() <= MAXIMUM_SEALED_RESOURCES,
            "Vworker service has too many sealed resources"
        );

        let now_unix_ms = now_unix_ms()?;
        let mut aliases = BTreeSet::new();
        let mut ciphertext_bytes = 0usize;
        for envelope in &self.sealed_resources {
            envelope.validate()?;
            let context = &envelope.context;
            if let Some(expires) = context.expires_unix_ms {
                anyhow::ensure!(
                    expires > now_unix_ms,
                    "sealed resource envelope has expired"
                );
            }
            anyhow::ensure!(
                context.deployment_id == deployment_id
                    && context.world_id == world_id
                    && context.runner_id == runner_id
                    && context.service_id == self.service_id,
                "sealed resource envelope belongs to another service deployment"
            );
            anyhow::ensure!(
                aliases.insert(context.resource_alias.as_str()),
                "duplicate sealed resource alias `{}`",
                context.resource_alias
            );
            ciphertext_bytes = ciphertext_bytes.saturating_add(envelope.ciphertext()?.len());
        }
        anyhow::ensure!(
            ciphertext_bytes <= MAXIMUM_SERVICE_CIPHERTEXT_BYTES,
            "Vworker service sealed-resource configuration is too large"
        );
        Ok(())
    }
}

fn validate_identifier(label: &str, value: &str) -> anyhow::Result<()> {
    anyhow::ensure!(!value.trim().is_empty(), "{label} is empty");
    anyhow::ensure!(value.len() <= 128, "{label} is too long");
    anyhow::ensure!(
        value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-' | b':')),
        "{label} contains an unsupported character"
    );
    Ok(())
}
