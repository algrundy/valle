use std::{
    collections::BTreeMap,
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};

use async_trait::async_trait;
use serde::Deserialize;
use uuid::Uuid;
use zeroize::Zeroizing;

use crate::proto::{
    deploy::DeploymentPlan,
    security::{EnvelopeAlgorithm, EnvelopeContext, SealedResourceEnvelope},
};

const SEALED_PAYLOAD_MAGIC: &[u8] = b"VALLE-SEALED-RESOURCE\0";
const MAXIMUM_SECRET_BYTES: usize = 16 * 1024;

/// Public encryption key selected for one service deployment. This is a
/// separate key family from the Ed25519 descriptor-verification keys: a
/// signing key must never be repurposed as an encryption key.
#[derive(Clone)]
pub struct RecipientKey {
    pub key_id: String,
    pub algorithm: EnvelopeAlgorithm,
    pub public_key: String,
}

impl RecipientKey {
    pub fn age_x25519(
        key_id: impl Into<String>,
        public_key: impl Into<String>,
    ) -> anyhow::Result<Self> {
        let key = Self {
            key_id: key_id.into(),
            algorithm: EnvelopeAlgorithm::AgeX25519,
            public_key: public_key.into(),
        };
        validate_key(&key)?;
        Ok(key)
    }
}

/// Identity presented to key and secret providers without exposing a full
/// mutable deployment plan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServiceIdentity {
    pub deployment_id: Uuid,
    pub world_id: String,
    pub runner_id: String,
    pub service_id: String,
    pub component_id: String,
    pub component_version: Option<String>,
}

/// Plain resource material returned by the future VGate/Vault adapter. It is
/// intentionally neither serializable nor debuggable. Dropping it zeroizes
/// the owned byte buffer.
pub struct ServiceResourceSecret {
    pub resource_alias: String,
    pub resource_id: String,
    pub credential_version: u64,
    pub expires_unix_ms: Option<u64>,
    secret: Zeroizing<Vec<u8>>,
}

impl ServiceResourceSecret {
    pub fn new(
        resource_alias: impl Into<String>,
        resource_id: impl Into<String>,
        credential_version: u64,
        expires_unix_ms: Option<u64>,
        secret: impl Into<Vec<u8>>,
    ) -> Self {
        Self {
            resource_alias: resource_alias.into(),
            resource_id: resource_id.into(),
            credential_version,
            expires_unix_ms,
            secret: Zeroizing::new(secret.into()),
        }
    }
}

/// Supplies encryption recipients. The first implementation is a static,
/// keyed public-key map, mirroring the existing descriptor-keyring shape.
/// Replace the provider—not the envelope contract—when VGate or a KMS owns
/// recipient registration and rotation.
#[async_trait]
pub trait RecipientKeyProvider: Send + Sync {
    async fn recipient_for(&self, service: &ServiceIdentity) -> anyhow::Result<RecipientKey>;
}

/// Supplies plaintext resource material to Valled just long enough to seal
/// it. Production should implement this against a secret broker. It must not
/// read credentials from Valang, a runner plan, or a NATS work envelope.
#[async_trait]
pub trait ServiceResourceProvider: Send + Sync {
    async fn resources_for(
        &self,
        service: &ServiceIdentity,
    ) -> anyhow::Result<Vec<ServiceResourceSecret>>;
}

/// Owned plaintext passed into a cipher. Implementations are responsible for
/// keeping it out of logs and allowing it to drop promptly; its buffer is
/// zeroized automatically.
pub struct SecretPlaintext(Zeroizing<Vec<u8>>);

#[derive(Debug)]
pub struct EncryptedPayload {
    pub algorithm: EnvelopeAlgorithm,
    pub bytes: Vec<u8>,
}

#[async_trait]
pub trait AsyncEnvelopeEncryptor: Send + Sync {
    async fn encrypt(
        &self,
        recipient: RecipientKey,
        plaintext: SecretPlaintext,
    ) -> anyhow::Result<EncryptedPayload>;
}

/// Real age/X25519 envelope encryption. The small CPU-bound encryption call
/// runs off Tokio's async worker threads; secret acquisition and deployment
/// orchestration remain asynchronous.
pub struct AgeX25519Encryptor;

#[async_trait]
impl AsyncEnvelopeEncryptor for AgeX25519Encryptor {
    async fn encrypt(
        &self,
        recipient: RecipientKey,
        plaintext: SecretPlaintext,
    ) -> anyhow::Result<EncryptedPayload> {
        anyhow::ensure!(
            recipient.algorithm == EnvelopeAlgorithm::AgeX25519,
            "age encryptor received an incompatible recipient key"
        );
        let public_key = recipient.public_key;
        let bytes = tokio::task::spawn_blocking(move || {
            let recipient = public_key
                .parse::<age::x25519::Recipient>()
                .map_err(|error| format!("invalid age/X25519 recipient: {error}"))?;
            age::encrypt(&recipient, plaintext.0.as_slice())
                .map_err(|error| format!("age encryption failed: {error}"))
        })
        .await
        .map_err(|error| anyhow::anyhow!("age encryption task failed: {error}"))?
        .map_err(anyhow::Error::msg)?;
        Ok(EncryptedPayload {
            algorithm: EnvelopeAlgorithm::AgeX25519,
            bytes,
        })
    }
}

/// Static recipient map for development and as the initial key-system
/// adapter. Only public encryption keys belong here.
pub struct StaticRecipientKeyProvider {
    active_key_id: String,
    keys: BTreeMap<String, RecipientKey>,
}

impl StaticRecipientKeyProvider {
    pub fn new(
        active_key_id: impl Into<String>,
        public_keys: BTreeMap<String, String>,
    ) -> anyhow::Result<Self> {
        let active_key_id = active_key_id.into();
        let keys = public_keys
            .into_iter()
            .map(|(id, public_key)| {
                let key = RecipientKey::age_x25519(id.clone(), public_key)?;
                Ok((id, key))
            })
            .collect::<anyhow::Result<BTreeMap<_, _>>>()?;
        anyhow::ensure!(
            keys.contains_key(&active_key_id),
            "active service recipient key `{active_key_id}` is not registered"
        );
        Ok(Self {
            active_key_id,
            keys,
        })
    }

    pub fn from_json(active_key_id: impl Into<String>, json: &str) -> anyhow::Result<Self> {
        let keys: BTreeMap<String, String> = serde_json::from_str(json)
            .map_err(|error| anyhow::anyhow!("invalid service recipient key map: {error}"))?;
        Self::new(active_key_id, keys)
    }
}

#[async_trait]
impl RecipientKeyProvider for StaticRecipientKeyProvider {
    async fn recipient_for(&self, _service: &ServiceIdentity) -> anyhow::Result<RecipientKey> {
        self.keys
            .get(&self.active_key_id)
            .cloned()
            .ok_or_else(|| anyhow::anyhow!("active service recipient key disappeared"))
    }
}

/// Explicit safe default while no external secret broker is installed.
/// Services still deploy, but receive no resource credentials.
pub struct NoServiceResources;

#[async_trait]
impl ServiceResourceProvider for NoServiceResources {
    async fn resources_for(
        &self,
        _service: &ServiceIdentity,
    ) -> anyhow::Result<Vec<ServiceResourceSecret>> {
        Ok(Vec::new())
    }
}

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

fn sealed_plaintext(
    context: &EnvelopeContext,
    secret: Zeroizing<Vec<u8>>,
) -> anyhow::Result<SecretPlaintext> {
    let context = serde_json::to_vec(context)?;
    let context_length = u32::try_from(context.len())?;
    let mut payload = Zeroizing::new(Vec::with_capacity(
        SEALED_PAYLOAD_MAGIC.len() + 4 + context.len() + secret.len(),
    ));
    payload.extend_from_slice(SEALED_PAYLOAD_MAGIC);
    payload.extend_from_slice(&context_length.to_be_bytes());
    payload.extend_from_slice(&context);
    payload.extend_from_slice(secret.as_slice());
    Ok(SecretPlaintext(payload))
}

fn validate_resource(resource: &ServiceResourceSecret) -> anyhow::Result<()> {
    validate_token("service resource alias", &resource.resource_alias)?;
    validate_token("service resource id", &resource.resource_id)?;
    anyhow::ensure!(
        resource.credential_version > 0,
        "service resource credential version must be positive"
    );
    anyhow::ensure!(
        !resource.secret.is_empty(),
        "service resource secret is empty"
    );
    anyhow::ensure!(
        resource.secret.len() <= MAXIMUM_SECRET_BYTES,
        "service resource secret is too large"
    );
    Ok(())
}

fn validate_key(key: &RecipientKey) -> anyhow::Result<()> {
    validate_token("recipient key id", &key.key_id)?;
    anyhow::ensure!(
        key.algorithm == EnvelopeAlgorithm::AgeX25519,
        "unsupported recipient-key algorithm"
    );
    key.public_key
        .parse::<age::x25519::Recipient>()
        .map_err(|error| anyhow::anyhow!("invalid age/X25519 recipient: {error}"))?;
    Ok(())
}

fn validate_token(label: &str, value: &str) -> anyhow::Result<()> {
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

fn now_unix_ms() -> anyhow::Result<u64> {
    Ok(SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis() as u64)
}

/// Shape reserved for the future VGate/Vault provider configuration. Keeping
/// it here prevents ad-hoc environment-variable secret loading from becoming
/// the accidental production contract.
#[derive(Debug, Clone, Deserialize)]
#[allow(dead_code)]
struct ExternalSecretProviderStub {
    endpoint: String,
    audience: String,
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::Engine as _;
    use valang::{CompileOptions, LanguageProfile};

    use crate::{deploy::planner, proto::deploy::DeploymentConfig};

    struct OneResource;

    #[async_trait]
    impl ServiceResourceProvider for OneResource {
        async fn resources_for(
            &self,
            _service: &ServiceIdentity,
        ) -> anyhow::Result<Vec<ServiceResourceSecret>> {
            Ok(vec![ServiceResourceSecret::new(
                "database",
                "facts-primary",
                7,
                None,
                br#"{"url":"postgres://secret"}"#.to_vec(),
            )])
        }
    }

    fn deployment_config() -> DeploymentConfig {
        DeploymentConfig {
            worker_image: "valle/vworker:test".into(),
            plan_bucket: "valle-plans".into(),
            minio_endpoint: "http://unused".into(),
            minio_region: "us-east-1".into(),
            minio_access_key: "development".into(),
            minio_secret_key: "development".into(),
            minio_allow_http: true,
        }
    }

    #[tokio::test]
    async fn seals_resources_only_for_resident_service_runners() -> anyhow::Result<()> {
        let manifest = valang::compile(
            r#"
system normalize {
 version: 1.0.0
 uses: valle:normalize@1.0.0
 match: { all: [raw] }
 reads: [raw]
 writes: [normalized]
}
system fact-store {
 version: 1.0.0
 uses: valle:fact-store@1.0.0
 lane: service
 reads: [normalized]
}
world demo { version: 1.0.0
 systems: [normalize@1.0.0, fact-store@1.0.0] }
"#,
            CompileOptions::system(LanguageProfile::Valle),
        )?;
        let mut deployments = planner::compile("manifest", &manifest, &deployment_config())?;
        let identity = age::x25519::Identity::generate();
        let public_key = identity.to_public().to_string();
        let keys = StaticRecipientKeyProvider::new(
            "service-key-v1",
            BTreeMap::from([("service-key-v1".into(), public_key)]),
        )?;
        let security = ServiceSecurity::new(
            Arc::new(OneResource),
            Arc::new(keys),
            Arc::new(AgeX25519Encryptor),
        );

        security.configure(&mut deployments).await?;

        let runners = &deployments[0].runners;
        assert!(runners.iter().any(|runner| runner.service.is_none()));
        let service = runners
            .iter()
            .find(|runner| runner.plan.tram_id == "fact-store")
            .unwrap()
            .service
            .as_ref()
            .unwrap();
        let envelope = &service.sealed_resources[0];
        assert_eq!(envelope.context.resource_alias, "database");
        assert_eq!(envelope.context.credential_version, 7);
        assert!(!envelope.ciphertext_base64.contains("postgres"));

        let ciphertext = envelope.ciphertext()?;
        let plaintext = age::decrypt(&identity, &ciphertext)?;
        assert!(plaintext.starts_with(SEALED_PAYLOAD_MAGIC));
        assert!(plaintext.ends_with(br#"{"url":"postgres://secret"}"#));
        Ok(())
    }

    #[test]
    fn ciphertext_tampering_is_rejected() -> anyhow::Result<()> {
        let context = EnvelopeContext {
            envelope_id: Uuid::now_v7(),
            deployment_id: Uuid::now_v7(),
            world_id: "demo".into(),
            runner_id: "facts".into(),
            service_id: "facts".into(),
            resource_alias: "database".into(),
            resource_id: "facts-primary".into(),
            credential_version: 1,
            recipient_key_id: "service-key-v1".into(),
            created_unix_ms: 1,
            expires_unix_ms: Some(2),
        };
        let mut envelope =
            SealedResourceEnvelope::new(EnvelopeAlgorithm::AgeX25519, context, b"ciphertext")?;
        envelope.ciphertext_base64 = base64::engine::general_purpose::STANDARD.encode(b"changed");
        assert!(envelope.validate().is_err());
        Ok(())
    }
}
