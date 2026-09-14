use std::collections::BTreeMap;

use async_trait::async_trait;
use serde::Deserialize;
use uuid::Uuid;
use valle_core::{security::EnvelopeAlgorithm, services::ServiceResourceKind};
use zeroize::Zeroizing;

use crate::deploy::security::aux::validate_key;

pub const MAXIMUM_SECRET_BYTES: usize = 16 * 1024;
/// The only development resource document this build understands.
pub const SERVICE_RESOURCE_DOCUMENT_SCHEMA_VERSION: u32 = 1;
/// The Sact resource-file schema whose documents this seals verbatim.
pub const SACT_RESOURCE_SCHEMA_VERSION: u32 = 1;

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
    /// The connection family this credential serves. Declared alongside the
    /// secret rather than parsed out of it, so Valled can check that a
    /// descriptor's requirements are met without ever reading the plaintext.
    pub kind: ServiceResourceKind,
    pub credential_version: u64,
    pub expires_unix_ms: Option<u64>,
    pub secret: Zeroizing<Vec<u8>>,
}

impl ServiceResourceSecret {
    pub fn new(
        resource_alias: impl Into<String>,
        resource_id: impl Into<String>,
        kind: ServiceResourceKind,
        credential_version: u64,
        expires_unix_ms: Option<u64>,
        secret: impl Into<Vec<u8>>,
    ) -> Self {
        Self {
            resource_alias: resource_alias.into(),
            resource_id: resource_id.into(),
            kind,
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
pub struct SecretPlaintext(pub Zeroizing<Vec<u8>>);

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
    pub active_key_id: String,
    pub keys: BTreeMap<String, RecipientKey>,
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

/// One credential from the mounted development document, held as the exact
/// bytes that will be sealed.
///
/// The plaintext is a *complete* Sact resource file, not just the backend
/// fields: the init container writes what it decrypts straight into the
/// resource directory, so anything less would force it to construct a
/// document it had not authenticated.
pub struct ConfiguredServiceResource {
    pub resource_alias: String,
    pub resource_id: String,
    pub kind: ServiceResourceKind,
    pub credential_version: u64,
    pub expires_unix_ms: Option<u64>,
    pub document: Zeroizing<Vec<u8>>,
}

/// Wire form of the development resource document.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ServiceResourceDocument {
    pub schema_version: u32,
    pub components: BTreeMap<String, Vec<ServiceResourceEntry>>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ServiceResourceEntry {
    pub resource_alias: String,
    pub resource_id: String,
    #[serde(default = "default_credential_version")]
    pub credential_version: u64,
    #[serde(default)]
    pub expires_unix_ms: Option<u64>,
    /// The complete Sact resource file, verbatim.
    pub resource: serde_json::Value,
}

const fn default_credential_version() -> u64 {
    1
}

/// Envelope fields every Sact resource file declares, read here so the
/// provider can check the document answers for the id it is filed under.
#[derive(Debug, Deserialize)]
pub struct SactResourceEnvelope {
    pub schema_version: u32,
    pub resource_id: String,
    pub kind: ServiceResourceKind,
}
