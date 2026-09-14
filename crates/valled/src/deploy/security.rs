use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

use async_trait::async_trait;
use serde::Deserialize;
use uuid::Uuid;
use zeroize::Zeroizing;

use valle_core::{
    security::{
        EnvelopeAlgorithm, EnvelopeContext, SealedResourceEnvelope, now_unix_ms, seal_payload,
    },
    services::ServiceResourceKind,
};

use crate::proto::{deploy::DeploymentPlan, security::VworkerServiceConfig};

const MAXIMUM_SECRET_BYTES: usize = 16 * 1024;
/// The only development resource document this build understands.
pub const SERVICE_RESOURCE_DOCUMENT_SCHEMA_VERSION: u32 = 1;
/// The Sact resource-file schema whose documents this seals verbatim.
const SACT_RESOURCE_SCHEMA_VERSION: u32 = 1;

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
    secret: Zeroizing<Vec<u8>>,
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

/// One credential from the mounted development document, held as the exact
/// bytes that will be sealed.
///
/// The plaintext is a *complete* Sact resource file, not just the backend
/// fields: the init container writes what it decrypts straight into the
/// resource directory, so anything less would force it to construct a
/// document it had not authenticated.
struct ConfiguredServiceResource {
    resource_alias: String,
    resource_id: String,
    kind: ServiceResourceKind,
    credential_version: u64,
    expires_unix_ms: Option<u64>,
    document: Zeroizing<Vec<u8>>,
}

/// Wire form of the development resource document.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ServiceResourceDocument {
    schema_version: u32,
    components: BTreeMap<String, Vec<ServiceResourceEntry>>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ServiceResourceEntry {
    resource_alias: String,
    resource_id: String,
    #[serde(default = "default_credential_version")]
    credential_version: u64,
    #[serde(default)]
    expires_unix_ms: Option<u64>,
    /// The complete Sact resource file, verbatim.
    resource: serde_json::Value,
}

const fn default_credential_version() -> u64 {
    1
}

/// Envelope fields every Sact resource file declares, read here so the
/// provider can check the document answers for the id it is filed under.
#[derive(Debug, Deserialize)]
struct SactResourceEnvelope {
    schema_version: u32,
    resource_id: String,
    kind: ServiceResourceKind,
}

/// A file-backed resource provider for development and demos.
///
/// This is the seam VGate or Vault replaces, and it is deliberately the
/// narrowest thing that gets Vreader and Vwriter to a working deployment:
/// one document, read once at startup, keyed by **component identity** rather
/// than by the Valang system name. A world may call its writer anything; the
/// credential it needs belongs to `vwriter` the component, so keying on the
/// authored name would make every rename a silent credential outage.
pub struct MountedServiceResourceProvider {
    resources_by_component: BTreeMap<String, Vec<ConfiguredServiceResource>>,
}

impl std::fmt::Debug for MountedServiceResourceProvider {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("MountedServiceResourceProvider")
            .field(
                "components",
                &self.resources_by_component.keys().collect::<Vec<_>>(),
            )
            .finish()
    }
}

impl MountedServiceResourceProvider {
    /// Reads the document named by `VALLED_SERVICE_RESOURCES_FILE`.
    pub async fn load(path: impl AsRef<std::path::Path>) -> anyhow::Result<Self> {
        let path = path.as_ref();
        let bytes = Zeroizing::new(tokio::fs::read(path).await.map_err(|error| {
            anyhow::anyhow!(
                "service resource file {} could not be read: {error}",
                path.display()
            )
        })?);
        // The parse error is discarded: serde quotes the input it choked on,
        // and the input here is a file full of credentials.
        Self::from_slice(&bytes).map_err(|error| {
            anyhow::anyhow!(
                "service resource file {} is invalid: {error}",
                path.display()
            )
        })
    }

    pub fn from_slice(bytes: &[u8]) -> anyhow::Result<Self> {
        let document: ServiceResourceDocument = serde_json::from_slice(bytes)
            .map_err(|_| anyhow::anyhow!("not a valid service resource document"))?;
        anyhow::ensure!(
            document.schema_version == SERVICE_RESOURCE_DOCUMENT_SCHEMA_VERSION,
            "unsupported service resource document schema version `{}`",
            document.schema_version
        );

        let mut resources_by_component = BTreeMap::new();
        for (component, entries) in document.components {
            validate_component_key(&component)?;
            anyhow::ensure!(
                !entries.is_empty(),
                "component `{component}` declares no service resources"
            );
            let mut aliases = BTreeSet::new();
            let mut identifiers = BTreeSet::new();
            let mut configured = Vec::with_capacity(entries.len());
            for entry in entries {
                validate_token("service resource alias", &entry.resource_alias)?;
                validate_token("service resource id", &entry.resource_id)?;
                anyhow::ensure!(
                    entry.credential_version > 0,
                    "service resource `{}` credential version must be positive",
                    entry.resource_alias
                );
                anyhow::ensure!(
                    aliases.insert(entry.resource_alias.clone()),
                    "component `{component}` declares alias `{}` twice",
                    entry.resource_alias
                );
                // Two aliases resolving to one id would produce two files with
                // the same name; the init container refuses that, and finding
                // out at deploy time is much better than at pod startup.
                anyhow::ensure!(
                    identifiers.insert(entry.resource_id.clone()),
                    "component `{component}` declares resource id `{}` twice",
                    entry.resource_id
                );
                configured.push(configured_resource(&component, entry)?);
            }
            resources_by_component.insert(component, configured);
        }
        Ok(Self {
            resources_by_component,
        })
    }

    /// Components this document carries credentials for. Component ids are
    /// configuration, not secrets.
    pub fn components(&self) -> impl Iterator<Item = &str> {
        self.resources_by_component.keys().map(String::as_str)
    }

    /// Resolves the most specific entry for a service.
    ///
    /// A versioned key wins over a bare one, so a document can pin a
    /// credential to `vwriter@1.1.0` while leaving `vwriter` as the default
    /// during a rollout.
    fn entries_for(&self, service: &ServiceIdentity) -> Option<&Vec<ConfiguredServiceResource>> {
        service
            .component_version
            .as_ref()
            .and_then(|version| {
                self.resources_by_component
                    .get(&format!("{}@{version}", service.component_id))
            })
            .or_else(|| self.resources_by_component.get(&service.component_id))
    }
}

/// Validates a `components` key: a component id, optionally pinned to a
/// version with `@`. It never becomes a path or a log-line field on its own,
/// but it is the selector a credential is filed under, so the grammar stays as
/// tight as an identifier's plus that one separator.
fn validate_component_key(value: &str) -> anyhow::Result<()> {
    let (component, version) = match value.split_once('@') {
        Some((component, version)) => (component, Some(version)),
        None => (value, None),
    };
    validate_token("service resource component", component)?;
    if let Some(version) = version {
        validate_token("service resource component version", version)?;
    }
    Ok(())
}

/// Validates one entry and captures its plaintext.
fn configured_resource(
    component: &str,
    entry: ServiceResourceEntry,
) -> anyhow::Result<ConfiguredServiceResource> {
    anyhow::ensure!(
        entry.resource.is_object(),
        "service resource `{}` for component `{component}` must be a JSON object",
        entry.resource_alias
    );
    let envelope: SactResourceEnvelope =
        serde_json::from_value(entry.resource.clone()).map_err(|_| {
            anyhow::anyhow!(
                "service resource `{}` for component `{component}` is not a Sact resource file",
                entry.resource_alias
            )
        })?;
    anyhow::ensure!(
        envelope.schema_version == SACT_RESOURCE_SCHEMA_VERSION,
        "service resource `{}` declares an unsupported Sact resource schema version",
        entry.resource_alias
    );
    // The declared id and the document's own id must agree. They become the
    // envelope route and the filename respectively, and a mismatch would mount
    // one credential under another's name.
    anyhow::ensure!(
        envelope.resource_id == entry.resource_id,
        "service resource `{}` declares id `{}` but its document says `{}`",
        entry.resource_alias,
        entry.resource_id,
        envelope.resource_id
    );

    let document = Zeroizing::new(serde_json::to_vec(&entry.resource)?);
    anyhow::ensure!(
        document.len() <= MAXIMUM_SECRET_BYTES,
        "service resource `{}` is too large to seal",
        entry.resource_alias
    );
    Ok(ConfiguredServiceResource {
        resource_alias: entry.resource_alias,
        resource_id: entry.resource_id,
        kind: envelope.kind,
        credential_version: entry.credential_version,
        expires_unix_ms: entry.expires_unix_ms,
        document,
    })
}

#[async_trait]
impl ServiceResourceProvider for MountedServiceResourceProvider {
    async fn resources_for(
        &self,
        service: &ServiceIdentity,
    ) -> anyhow::Result<Vec<ServiceResourceSecret>> {
        let Some(entries) = self.entries_for(service) else {
            // Not an error: a service that needs nothing is a normal service,
            // and the coverage check in `ServiceSecurity::configure` is what
            // catches one that needed something.
            return Ok(Vec::new());
        };
        Ok(entries
            .iter()
            .map(|entry| {
                ServiceResourceSecret::new(
                    &entry.resource_alias,
                    &entry.resource_id,
                    entry.kind,
                    entry.credential_version,
                    entry.expires_unix_ms,
                    entry.document.to_vec(),
                )
            })
            .collect())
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

/// Builds the resource-sealing pipeline from the environment, if it is
/// configured at all.
///
/// The all-or-nothing rule is deliberate. A half-configured security pipeline
/// is the worst of the three states: it looks configured to an operator
/// reading the environment, and it silently seals nothing. So either none of
/// these variables is set — a component-only installation, which needs no
/// credentials — or all three are, and any gap fails startup.
///
/// Valled receives **public** keys only. The matching private age identity
/// lives in the Kubernetes runtime Secret under `service-identity`, is mounted
/// into one init container, and never reaches this process.
pub fn service_security_from_environment() -> anyhow::Result<Option<Arc<ServiceSecurity>>> {
    const RESOURCES: &str = "VALLED_SERVICE_RESOURCES_FILE";
    const KEY_ID: &str = "VALLED_SERVICE_RECIPIENT_KEY_ID";
    const KEYS: &str = "VALLED_SERVICE_RECIPIENT_KEYS_JSON";

    let settings = [RESOURCES, KEY_ID, KEYS].map(|name| {
        (
            name,
            std::env::var(name)
                .ok()
                .filter(|value| !value.trim().is_empty()),
        )
    });
    if settings.iter().all(|(_, value)| value.is_none()) {
        tracing::info!(
            "no service security is configured; only credential-free services can be deployed"
        );
        return Ok(None);
    }
    let missing: Vec<&str> = settings
        .iter()
        .filter(|(_, value)| value.is_none())
        .map(|(name, _)| *name)
        .collect();
    anyhow::ensure!(
        missing.is_empty(),
        "service security is partially configured; {} {} also required",
        missing.join(", "),
        if missing.len() == 1 { "is" } else { "are" }
    );
    let [(_, resources_file), (_, key_id), (_, keys_json)] = settings;
    let (resources_file, key_id, keys_json) = (
        resources_file.expect("checked above"),
        key_id.expect("checked above"),
        keys_json.expect("checked above"),
    );

    // Reading the document here, synchronously, keeps a credential file that
    // cannot be read or parsed from becoming a deployment-time surprise.
    //
    // The buffer is zeroizing for the same reason the async loader's is: this
    // is the complete plaintext of every credential Valled will ever seal, and
    // an ordinary `Vec` would leave it in freed heap for the life of the
    // process.
    let document = Zeroizing::new(std::fs::read(&resources_file).map_err(|error| {
        anyhow::anyhow!("{RESOURCES} ({resources_file}) could not be read: {error}")
    })?);
    let resources = MountedServiceResourceProvider::from_slice(&document)
        .map_err(|error| anyhow::anyhow!("{RESOURCES} ({resources_file}) is invalid: {error}"))?;
    let keys = StaticRecipientKeyProvider::from_json(&key_id, &keys_json)
        .map_err(|error| anyhow::anyhow!("{KEYS} is invalid: {error}"))?;

    tracing::info!(
        recipient_key_id = %key_id,
        components = ?resources.components().collect::<Vec<_>>(),
        "service resource sealing is enabled"
    );
    Ok(Some(Arc::new(ServiceSecurity::new(
        Arc::new(resources),
        Arc::new(keys),
        Arc::new(AgeX25519Encryptor),
    ))))
}

/// Checks that the provider supplied a credential for every connection family
/// the resolved native descriptor declares it needs.
///
/// A runner with no resolved descriptor is not checked here: Valled refuses
/// that separately, when it renders the pod, and duplicating the diagnostic
/// would only make the earlier one harder to find.
fn require_resource_coverage(
    service_config: &VworkerServiceConfig,
    identity: &ServiceIdentity,
    resources: &[ServiceResourceSecret],
) -> anyhow::Result<()> {
    let Some(native) = &service_config.native else {
        return Ok(());
    };
    let supplied: BTreeSet<ServiceResourceKind> =
        resources.iter().map(|resource| resource.kind).collect();
    let missing: Vec<String> = native
        .descriptor
        .required_resources
        .difference(&supplied)
        .map(ServiceResourceKind::to_string)
        .collect();
    anyhow::ensure!(
        missing.is_empty(),
        "service `{}` in world `{}` requires {} credentials that no provider supplied",
        identity.service_id,
        identity.world_id,
        missing.join(", ")
    );
    Ok(())
}

/// Frames the resource body with the context that must be found again, byte
/// for byte, inside the ciphertext. The framing lives in Core so the init
/// container that opens this cannot drift from the code that wrote it.
fn sealed_plaintext(
    context: &EnvelopeContext,
    secret: Zeroizing<Vec<u8>>,
) -> anyhow::Result<SecretPlaintext> {
    Ok(SecretPlaintext(Zeroizing::new(seal_payload(
        context,
        secret.as_slice(),
    )?)))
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
                ServiceResourceKind::Postgres,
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

    const RESOURCES_FILE: &str = "VALLED_SERVICE_RESOURCES_FILE";
    const KEY_ID: &str = "VALLED_SERVICE_RECIPIENT_KEY_ID";
    const KEYS_JSON: &str = "VALLED_SERVICE_RECIPIENT_KEYS_JSON";

    fn resource_document() -> String {
        r#"{
          "schema_version": 1,
          "components": {
            "valle:fact-store": [
              {
                "resource_alias": "minio-primary",
                "resource_id": "minio-primary",
                "credential_version": 1,
                "expires_unix_ms": null,
                "resource": {
                  "schema_version": 1,
                  "resource_id": "minio-primary",
                  "kind": "minio",
                  "endpoint": "http://minio.valle.svc.cluster.local:9000",
                  "region": "us-east-1",
                  "access_key_id": "minioadmin",
                  "secret_access_key": "hunter2",
                  "allow_http": true
                }
              }
            ]
          }
        }"#
        .to_owned()
    }

    fn service_identity(component_id: &str, version: Option<&str>) -> ServiceIdentity {
        ServiceIdentity {
            deployment_id: Uuid::now_v7(),
            world_id: "demo".into(),
            runner_id: "fact-store".into(),
            service_id: "fact-store".into(),
            component_id: component_id.into(),
            component_version: version.map(str::to_owned),
        }
    }

    #[tokio::test]
    async fn the_mounted_provider_seals_the_whole_sact_resource_file() -> anyhow::Result<()> {
        let provider = MountedServiceResourceProvider::from_slice(resource_document().as_bytes())?;

        let resources = provider
            .resources_for(&service_identity("valle:fact-store", None))
            .await?;

        assert_eq!(resources.len(), 1);
        let resource = &resources[0];
        assert_eq!(resource.resource_alias, "minio-primary");
        assert_eq!(resource.resource_id, "minio-primary");
        assert_eq!(resource.kind, ServiceResourceKind::Minio);
        assert_eq!(resource.credential_version, 1);

        // The plaintext is a complete resource file, so the init container can
        // write exactly what it decrypted rather than assembling a document it
        // never authenticated.
        let document: serde_json::Value = serde_json::from_slice(&resource.secret)?;
        assert_eq!(document["schema_version"], 1);
        assert_eq!(document["resource_id"], "minio-primary");
        assert_eq!(document["kind"], "minio");
        assert_eq!(document["secret_access_key"], "hunter2");
        Ok(())
    }

    #[tokio::test]
    async fn a_component_the_document_does_not_mention_gets_nothing() -> anyhow::Result<()> {
        let provider = MountedServiceResourceProvider::from_slice(resource_document().as_bytes())?;

        assert!(
            provider
                .resources_for(&service_identity("some-other-service", None))
                .await?
                .is_empty()
        );
        Ok(())
    }

    #[tokio::test]
    async fn a_versioned_entry_wins_over_the_bare_component_default() -> anyhow::Result<()> {
        let document = resource_document().replace(
            r#""valle:fact-store": ["#,
            r#""valle:fact-store@1.1.0": [
              {
                "resource_alias": "minio-primary",
                "resource_id": "minio-next",
                "resource": {
                  "schema_version": 1,
                  "resource_id": "minio-next",
                  "kind": "minio",
                  "endpoint": "http://minio.valle.svc.cluster.local:9000",
                  "region": "us-east-1",
                  "access_key_id": "rotated",
                  "secret_access_key": "rotated",
                  "allow_http": true
                }
              }
            ],
            "valle:fact-store": ["#,
        );
        let provider = MountedServiceResourceProvider::from_slice(document.as_bytes())?;

        let pinned = provider
            .resources_for(&service_identity("valle:fact-store", Some("1.1.0")))
            .await?;
        let default = provider
            .resources_for(&service_identity("valle:fact-store", Some("1.0.0")))
            .await?;

        assert_eq!(pinned[0].resource_id, "minio-next");
        assert_eq!(default[0].resource_id, "minio-primary");
        Ok(())
    }

    #[test]
    fn a_resource_document_that_contradicts_itself_is_refused() {
        let cases = [
            (
                resource_document().replace(
                    r#""schema_version": 1,
          "components""#,
                    r#""schema_version": 2,
          "components""#,
                ),
                "schema version",
            ),
            (
                // The filed id and the document's own id must agree: they
                // become the envelope route and the filename.
                resource_document().replace(
                    r#""resource_id": "minio-primary",
                "credential_version""#,
                    r#""resource_id": "minio-elsewhere",
                "credential_version""#,
                ),
                "but its document says",
            ),
            (
                resource_document()
                    .replace(r#""credential_version": 1"#, r#""credential_version": 0"#),
                "must be positive",
            ),
            (
                resource_document().replace(r#""kind": "minio""#, r#""kind": "cassandra""#),
                "not a Sact resource file",
            ),
            (
                resource_document().replace(
                    r#""components": {"#,
                    r#""components": {
              "../escape": [],"#,
                ),
                "unsupported character",
            ),
        ];
        for (document, expected) in cases {
            let error = MountedServiceResourceProvider::from_slice(document.as_bytes())
                .expect_err("the document must be refused")
                .to_string();
            assert!(error.contains(expected), "expected {expected}: {error}");
        }
    }

    #[test]
    fn two_aliases_cannot_resolve_to_one_filename() {
        let document = resource_document().replace(
            r#""valle:fact-store": ["#,
            r#""valle:fact-store": [
              {
                "resource_alias": "minio-secondary",
                "resource_id": "minio-primary",
                "resource": {
                  "schema_version": 1,
                  "resource_id": "minio-primary",
                  "kind": "minio",
                  "endpoint": "http://minio:9000",
                  "region": "us-east-1",
                  "access_key_id": "a",
                  "secret_access_key": "b",
                  "allow_http": true
                }
              },"#,
        );
        let error = MountedServiceResourceProvider::from_slice(document.as_bytes())
            .expect_err("a duplicate resource id must be refused")
            .to_string();
        assert!(error.contains("twice"), "{error}");
    }

    /// Serializing a provider-supplied secret must never round-trip a
    /// credential into somewhere it can be logged.
    #[tokio::test]
    async fn the_plaintext_only_ever_lives_in_a_zeroizing_buffer() -> anyhow::Result<()> {
        let provider = MountedServiceResourceProvider::from_slice(resource_document().as_bytes())?;
        let resources = provider
            .resources_for(&service_identity("valle:fact-store", None))
            .await?;

        let debug = format!("{provider:?}");
        assert!(!debug.contains("hunter2"), "{debug}");
        assert!(debug.contains("valle:fact-store"));
        // `ServiceResourceSecret` is deliberately neither Debug nor
        // Serialize; the only way to the bytes is the private field, which
        // this module can reach and nothing outside it can.
        assert!(resources[0].secret.ends_with(b"}"));
        Ok(())
    }

    #[tokio::test]
    async fn a_descriptor_requiring_a_credential_no_provider_supplies_fails_configuration()
    -> anyhow::Result<()> {
        struct NothingUseful;

        #[async_trait]
        impl ServiceResourceProvider for NothingUseful {
            async fn resources_for(
                &self,
                _service: &ServiceIdentity,
            ) -> anyhow::Result<Vec<ServiceResourceSecret>> {
                // A MinIO-requiring service handed only a Postgres credential
                // is exactly the "healthy candidate with an empty resource
                // directory" this check exists to prevent.
                Ok(vec![ServiceResourceSecret::new(
                    "database",
                    "facts-primary",
                    ServiceResourceKind::Postgres,
                    1,
                    None,
                    br#"{"schema_version":1,"resource_id":"facts-primary","kind":"postgres"}"#
                        .to_vec(),
                )])
            }
        }

        let mut deployments = service_deployment()?;
        let security = ServiceSecurity::new(
            Arc::new(NothingUseful),
            Arc::new(recipient_keys()?.1),
            Arc::new(AgeX25519Encryptor),
        );

        let error = security
            .configure(&mut deployments)
            .await
            .expect_err("a service whose credentials are missing must not deploy")
            .to_string();

        assert!(error.contains("minio"), "{error}");
        assert!(error.contains("no provider supplied"), "{error}");
        Ok(())
    }

    #[tokio::test]
    async fn a_configured_service_gets_an_envelope_no_two_deployments_share() -> anyhow::Result<()>
    {
        let (identity, keys) = recipient_keys()?;
        let provider = MountedServiceResourceProvider::from_slice(resource_document().as_bytes())?;
        let security = ServiceSecurity::new(
            Arc::new(provider),
            Arc::new(keys),
            Arc::new(AgeX25519Encryptor),
        );

        let mut first = service_deployment()?;
        let mut second = service_deployment()?;
        security.configure(&mut first).await?;
        security.configure(&mut second).await?;

        let first = sealed(&first);
        let second = sealed(&second);
        assert_ne!(
            first.context.deployment_id, second.context.deployment_id,
            "each deployment is its own revision"
        );
        // Same plaintext, different deployment: the ciphertexts must not be
        // interchangeable, or a leaked envelope would be replayable.
        assert_ne!(first.ciphertext_base64, second.ciphertext_base64);
        assert_ne!(first.context.envelope_id, second.context.envelope_id);

        // Nothing in the published plan is plaintext.
        let plan = serde_json::to_string(&first)?;
        for secret in ["hunter2", "minioadmin", "minio.valle.svc"] {
            assert!(!plan.contains(secret), "{secret} leaked: {plan}");
        }

        let plaintext = age::decrypt(&identity, &first.ciphertext()?)?;
        assert!(plaintext.ends_with(b"}"));
        assert!(
            String::from_utf8_lossy(&plaintext).contains("hunter2"),
            "the sealed body must be the whole resource file"
        );
        Ok(())
    }

    #[tokio::test]
    async fn a_provider_failure_aborts_before_anything_is_sealed() -> anyhow::Result<()> {
        struct Broken;

        #[async_trait]
        impl ServiceResourceProvider for Broken {
            async fn resources_for(
                &self,
                _service: &ServiceIdentity,
            ) -> anyhow::Result<Vec<ServiceResourceSecret>> {
                anyhow::bail!("the secret broker is unreachable")
            }
        }

        let mut deployments = service_deployment()?;
        let security = ServiceSecurity::new(
            Arc::new(Broken),
            Arc::new(recipient_keys()?.1),
            Arc::new(AgeX25519Encryptor),
        );

        let error = security
            .configure(&mut deployments)
            .await
            .expect_err("a broker outage must not produce a deployable plan")
            .to_string();

        assert!(error.contains("secret broker"), "{error}");
        assert!(
            deployments[0]
                .runners
                .iter()
                .filter_map(|runner| runner.service.as_ref())
                .all(|service| service.sealed_resources.is_empty())
        );
        Ok(())
    }

    #[tokio::test]
    async fn an_encryption_failure_aborts_before_anything_is_sealed() -> anyhow::Result<()> {
        struct Broken;

        #[async_trait]
        impl AsyncEnvelopeEncryptor for Broken {
            async fn encrypt(
                &self,
                _recipient: RecipientKey,
                _plaintext: SecretPlaintext,
            ) -> anyhow::Result<EncryptedPayload> {
                anyhow::bail!("the cipher is unavailable")
            }
        }

        let mut deployments = service_deployment()?;
        let provider = MountedServiceResourceProvider::from_slice(resource_document().as_bytes())?;
        let security = ServiceSecurity::new(
            Arc::new(provider),
            Arc::new(recipient_keys()?.1),
            Arc::new(Broken),
        );

        assert!(security.configure(&mut deployments).await.is_err());
        assert!(
            deployments[0]
                .runners
                .iter()
                .filter_map(|runner| runner.service.as_ref())
                .all(|service| service.sealed_resources.is_empty())
        );
        Ok(())
    }

    #[tokio::test]
    async fn a_credentialed_service_never_reaches_plan_publication_without_security()
    -> anyhow::Result<()> {
        let plans = Arc::new(object_store::memory::InMemory::new());
        let manifest = service_manifest()?;
        let deployer =
            crate::deploy::actuate::Deployer::with_store(deployment_config(), plans.clone())
                .with_native_services(vec![minio_descriptor()?]);

        let error = deployer
            .deploy("manifest", &manifest)
            .await
            .expect_err("a service requiring MinIO must not deploy uncredentialed")
            .to_string();

        assert!(
            error.contains("no service security is configured"),
            "{error}"
        );
        assert!(error.contains("minio"), "{error}");
        // Nothing was published: not the runner plan, not the deployment plan.
        use futures_util::StreamExt as _;
        let published = object_store::ObjectStore::list(plans.as_ref(), None)
            .collect::<Vec<_>>()
            .await;
        assert!(
            published.is_empty(),
            "{} objects were published",
            published.len()
        );
        Ok(())
    }

    #[tokio::test]
    async fn a_resource_free_service_deploys_with_no_security_at_all() -> anyhow::Result<()> {
        let plans = Arc::new(object_store::memory::InMemory::new());
        let mut descriptor = minio_descriptor()?;
        descriptor.required_resources.clear();
        let deployer =
            crate::deploy::actuate::Deployer::with_store(deployment_config(), plans.clone())
                .with_native_services(vec![descriptor]);

        let deployments = deployer.deploy("manifest", &service_manifest()?).await?;

        assert_eq!(deployments.len(), 1);
        assert!(
            deployments[0]
                .runners
                .iter()
                .filter_map(|runner| runner.service.as_ref())
                .all(|service| service.sealed_resources.is_empty())
        );
        Ok(())
    }

    #[tokio::test]
    async fn a_component_only_world_deploys_with_no_security_at_all() -> anyhow::Result<()> {
        let manifest = valang::compile(
            r#"
system normalize {
 version: 1.0.0
 uses: valle:normalize@1.0.0
 match: { all: [raw] }
 reads: [raw]
 writes: [normalized]
}
world demo { version: 1.0.0
 systems: [normalize@1.0.0] }
"#,
            CompileOptions::system(LanguageProfile::Valle),
        )?;
        let deployer = crate::deploy::actuate::Deployer::with_store(
            deployment_config(),
            Arc::new(object_store::memory::InMemory::new()),
        );

        let deployments = deployer.deploy("manifest", &manifest).await?;

        assert_eq!(deployments.len(), 1);
        assert!(
            deployments[0]
                .runners
                .iter()
                .all(|runner| runner.service.is_none())
        );
        Ok(())
    }

    /// The environment builder mutates process state, so its cases run in one
    /// test under one lock rather than racing each other across threads.
    #[test]
    fn the_startup_builder_is_all_or_nothing() {
        static GUARD: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _guard = GUARD.lock().unwrap_or_else(|error| error.into_inner());

        let scratch = std::env::temp_dir().join(format!(
            "valled-service-resources-{}.json",
            std::process::id()
        ));
        std::fs::write(&scratch, resource_document()).unwrap();
        let keys = format!(
            r#"{{"service-key-v1":"{}"}}"#,
            age::x25519::Identity::generate().to_public()
        );

        let set = |values: &[(&str, Option<&str>)]| {
            for name in [RESOURCES_FILE, KEY_ID, KEYS_JSON] {
                unsafe { std::env::remove_var(name) };
            }
            for (name, value) in values {
                if let Some(value) = value {
                    unsafe { std::env::set_var(name, value) };
                }
            }
        };

        // A component-only installation needs none of this and must start.
        set(&[]);
        assert!(
            service_security_from_environment()
                .expect("an unconfigured installation must start")
                .is_none()
        );

        let complete: [(&str, Option<&str>); 3] = [
            (RESOURCES_FILE, Some(scratch.to_str().unwrap())),
            (KEY_ID, Some("service-key-v1")),
            (KEYS_JSON, Some(&keys)),
        ];

        // Every proper subset is a misconfiguration, not a partial feature: it
        // reads as "configured" to an operator and seals nothing.
        for omitted in 0..complete.len() {
            let mut partial = complete;
            partial[omitted].1 = None;
            set(&partial);
            let error = match service_security_from_environment() {
                Err(error) => error.to_string(),
                Ok(_) => panic!("a partial configuration must fail startup"),
            };
            assert!(error.contains("partially configured"), "{error}");
            assert!(error.contains(complete[omitted].0), "{error}");
        }

        set(&complete);
        assert!(
            service_security_from_environment()
                .expect("a complete configuration must build")
                .is_some()
        );

        // A named file that is not there is a startup failure, not a silent
        // "no credentials".
        set(&[
            (RESOURCES_FILE, Some("/nonexistent/service-resources.json")),
            (KEY_ID, Some("service-key-v1")),
            (KEYS_JSON, Some(&keys)),
        ]);
        assert!(service_security_from_environment().is_err());

        // So is a key map that does not contain the active key.
        set(&[
            (RESOURCES_FILE, Some(scratch.to_str().unwrap())),
            (KEY_ID, Some("service-key-v9")),
            (KEYS_JSON, Some(&keys)),
        ]);
        assert!(service_security_from_environment().is_err());

        set(&[]);
        let _ = std::fs::remove_file(&scratch);
    }

    fn service_manifest() -> anyhow::Result<valang::ValangManifest> {
        Ok(valang::compile(
            r#"
system fact-store {
 version: 1.0.0
 uses: valle:fact-store@1.0.0
 lane: service
 reads: [facts]
}
world demo { version: 1.0.0
 systems: [fact-store@1.0.0] }
"#,
            CompileOptions::system(LanguageProfile::Valle),
        )?)
    }

    /// One world with one credential-requiring resident service.
    fn service_deployment() -> anyhow::Result<Vec<crate::proto::deploy::DeploymentPlan>> {
        let manifest = service_manifest()?;
        let mut deployments = planner::compile("manifest", &manifest, &deployment_config())?;
        planner::attach_native_services(&manifest, &mut deployments, &[minio_descriptor()?])?;
        Ok(deployments)
    }

    fn sealed(
        deployments: &[crate::proto::deploy::DeploymentPlan],
    ) -> &valle_core::security::SealedResourceEnvelope {
        &deployments[0]
            .runners
            .iter()
            .find_map(|runner| runner.service.as_ref())
            .expect("the world contains a service runner")
            .sealed_resources[0]
    }

    fn recipient_keys() -> anyhow::Result<(age::x25519::Identity, StaticRecipientKeyProvider)> {
        let identity = age::x25519::Identity::generate();
        let keys = StaticRecipientKeyProvider::new(
            "service-key-v1",
            BTreeMap::from([("service-key-v1".into(), identity.to_public().to_string())]),
        )?;
        Ok((identity, keys))
    }

    /// A native descriptor that declares it needs MinIO, so the coverage check
    /// above has something to check.
    fn minio_descriptor() -> anyhow::Result<valle_core::services::NativeServiceDescriptor> {
        use valle_core::{
            components::{
                ComponentCatalog, ComponentCatalogKind, ComponentExecutionMode, ComponentId,
                ComponentVersion, ContractId,
            },
            objects::{ContentDigest, ObjectRef},
            services::{
                NativeServiceDescriptor, OciImageReference,
                SERVICE_CONFIGURATION_SCHEMA_MEDIA_TYPE, ServiceHttpEndpoint, ServiceStartup,
            },
        };

        let accepts = BTreeSet::from([ContractId::declared("facts")?]);
        let emits = BTreeSet::new();
        Ok(NativeServiceDescriptor {
            service_id: ComponentId::declared("valle:fact-store")?,
            version: ComponentVersion::declared("1.0.0")?,
            image: OciImageReference::pinned(
                "registry.local/valle/fact-store",
                ContentDigest::sha256("b".repeat(64))?,
            )?,
            startup: ServiceStartup {
                executable: "fact-store".into(),
                arguments: vec!["serve".into()],
            },
            http: ServiceHttpEndpoint {
                port: 8080,
                liveness_path: "/health/live".into(),
                readiness_path: "/health/ready".into(),
            },
            configuration_schema: ObjectRef::immutable(
                "primary",
                "valle-services",
                "schemas/fact-store/1.0.0/config.schema.json",
                ContentDigest::blake3("a".repeat(64))?,
                512,
                SERVICE_CONFIGURATION_SCHEMA_MEDIA_TYPE,
            )?,
            required_resources: BTreeSet::from([ServiceResourceKind::Minio]),
            accepts: accepts.clone(),
            emits: emits.clone(),
            catalog: ComponentCatalog::minimal(
                "catalog/fact-store",
                "Fact store",
                "Stores facts through pinned destination bindings.",
                ComponentCatalogKind::Service,
                ComponentExecutionMode::Resident,
                "store",
                "facts",
                &accepts,
                &emits,
            ),
        })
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
        assert!(plaintext.starts_with(valle_core::security::SEALED_PAYLOAD_MAGIC));
        assert!(plaintext.ends_with(br#"{"url":"postgres://secret"}"#));
        Ok(())
    }
}
