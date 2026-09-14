use std::{
    collections::BTreeSet,
    time::{SystemTime, UNIX_EPOCH},
};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;
use valle_core::{
    objects::ContentDigest, plans::ComponentBinding, services::NativeServiceDescriptor,
};

const ENVELOPE_SCHEMA_VERSION: u32 = 1;
const SERVICE_SECURITY_SCHEMA_VERSION: u32 = 1;
const MAXIMUM_SEALED_RESOURCES: usize = 16;
const MAXIMUM_CIPHERTEXT_BYTES: usize = 32 * 1024;
const MAXIMUM_SERVICE_CIPHERTEXT_BYTES: usize = 64 * 1024;

/// Encryption format used for a sealed resource bundle.
///
/// This is deliberately an enum rather than an implied implementation so a
/// future KMS or OpenPGP backend can coexist with age without changing the
/// deployment-plan shape.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EnvelopeAlgorithm {
    AgeX25519,
}

/// Public context duplicated inside the encrypted payload. A future Vworker
/// decryptor must compare every field after decryption before using the
/// secret, preventing a valid ciphertext from being replayed into another
/// deployment, runner, service, or resource slot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EnvelopeContext {
    pub envelope_id: Uuid,
    pub deployment_id: Uuid,
    pub world_id: String,
    pub runner_id: String,
    pub service_id: String,
    pub resource_alias: String,
    pub resource_id: String,
    pub credential_version: u64,
    pub recipient_key_id: String,
    pub created_unix_ms: u64,
    pub expires_unix_ms: Option<u64>,
}

impl EnvelopeContext {
    fn validate(&self) -> anyhow::Result<()> {
        anyhow::ensure!(!self.envelope_id.is_nil(), "sealed envelope id is nil");
        anyhow::ensure!(
            !self.deployment_id.is_nil(),
            "sealed envelope deployment id is nil"
        );
        validate_identifier("sealed envelope world id", &self.world_id)?;
        validate_identifier("sealed envelope runner id", &self.runner_id)?;
        validate_identifier("sealed envelope service id", &self.service_id)?;
        validate_identifier("sealed envelope resource alias", &self.resource_alias)?;
        validate_identifier("sealed envelope resource id", &self.resource_id)?;
        validate_identifier("sealed envelope recipient key id", &self.recipient_key_id)?;
        anyhow::ensure!(
            self.credential_version > 0,
            "sealed envelope credential version must be positive"
        );
        anyhow::ensure!(
            self.created_unix_ms > 0,
            "sealed envelope creation time must be positive"
        );
        if let Some(expires) = self.expires_unix_ms {
            anyhow::ensure!(
                expires > self.created_unix_ms,
                "sealed envelope expiry must be after its creation time"
            );
        }
        Ok(())
    }
}

/// Ciphertext safe to persist in PostgreSQL/MinIO and expose to the runtime.
/// The corresponding private identity is never represented by this type.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SealedResourceEnvelope {
    pub schema_version: u32,
    pub algorithm: EnvelopeAlgorithm,
    pub context: EnvelopeContext,
    pub ciphertext_base64: String,
    pub ciphertext_blake3: String,
}

impl SealedResourceEnvelope {
    pub fn new(
        algorithm: EnvelopeAlgorithm,
        context: EnvelopeContext,
        ciphertext: &[u8],
    ) -> anyhow::Result<Self> {
        let envelope = Self {
            schema_version: ENVELOPE_SCHEMA_VERSION,
            algorithm,
            context,
            ciphertext_base64: STANDARD.encode(ciphertext),
            ciphertext_blake3: blake3::hash(ciphertext).to_hex().to_string(),
        };
        envelope.validate()?;
        Ok(envelope)
    }

    pub fn validate(&self) -> anyhow::Result<()> {
        anyhow::ensure!(
            self.schema_version == ENVELOPE_SCHEMA_VERSION,
            "unsupported sealed envelope schema version `{}`",
            self.schema_version
        );
        self.context.validate()?;
        let ciphertext = self.ciphertext()?;
        anyhow::ensure!(
            !ciphertext.is_empty(),
            "sealed envelope ciphertext is empty"
        );
        anyhow::ensure!(
            ciphertext.len() <= MAXIMUM_CIPHERTEXT_BYTES,
            "sealed envelope ciphertext is too large"
        );
        let declared = ContentDigest::blake3(self.ciphertext_blake3.clone())?;
        anyhow::ensure!(
            blake3::hash(&ciphertext).to_hex().as_str() == declared.hex(),
            "sealed envelope ciphertext digest does not match its bytes"
        );
        Ok(())
    }

    pub fn ciphertext(&self) -> anyhow::Result<Vec<u8>> {
        anyhow::ensure!(
            self.ciphertext_base64.len() <= MAXIMUM_CIPHERTEXT_BYTES * 4 / 3 + 8,
            "sealed envelope ciphertext encoding is too large"
        );
        STANDARD
            .decode(&self.ciphertext_base64)
            .map_err(|error| anyhow::anyhow!("sealed envelope ciphertext is not base64: {error}"))
    }
}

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

        let now_unix_ms = SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis() as u64;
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
