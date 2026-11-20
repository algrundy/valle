use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use crate::{
    components::{
        ComponentCatalog, ComponentExecutionMode, ComponentId, ComponentVersion, ContractId,
    },
    context::ExecutionContext,
    jobs::TypedObjectRef,
    objects::{ContentDigest, DigestAlgorithm, ObjectRef, validate_token},
    transport::PublishedOutput,
};

pub const SERVICE_CONFIGURATION_SCHEMA_MEDIA_TYPE: &str = "application/schema+json";

/// Headers carrying the end-user identity a colocated Vworker has already
/// authenticated, on its way to the Sact service beside it.
///
/// The mounted bearer token proves only *who is calling*: the Vworker in this
/// pod. It says nothing about *on whose behalf*. Keeping tenant identity in
/// headers rather than in request JSON preserves the rule that a caller can
/// never name its own principal in a body a handler deserializes — the
/// authenticator is still the only thing that may construct an authoritative
/// context.
pub const VALLE_PRINCIPAL_HEADER: &str = "x-valle-principal-id";
pub const VALLE_SPACE_HEADER: &str = "x-valle-space-id";
/// The deployment the caller believes it is addressing. A service refuses a
/// request whose value is not the immutable `deployment_id` in its own
/// configuration, so a token that leaks cannot be replayed into another
/// revision.
pub const VALLE_DEPLOYMENT_HEADER: &str = "x-valle-deployment-id";

/// A container image reference that cannot lose its immutable content pin.
///
/// Keeping the repository and digest separate prevents a mutable tag from
/// accidentally becoming the deployment identity. Render it with
/// [`OciImageReference::pinned_reference`] when constructing an OCI or
/// Kubernetes workload.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OciImageReference {
    repository: String,
    digest: ContentDigest,
}

impl OciImageReference {
    pub fn pinned(repository: impl Into<String>, digest: ContentDigest) -> anyhow::Result<Self> {
        let image = Self {
            repository: repository.into(),
            digest,
        };
        image.validate()?;
        Ok(image)
    }

    pub fn repository(&self) -> &str {
        &self.repository
    }

    pub fn digest(&self) -> &ContentDigest {
        &self.digest
    }

    pub fn pinned_reference(&self) -> String {
        format!("{}@sha256:{}", self.repository, self.digest.hex())
    }

    pub fn validate(&self) -> anyhow::Result<()> {
        anyhow::ensure!(
            !self.repository.is_empty() && self.repository.len() <= 512,
            "OCI image repository must contain between 1 and 512 characters"
        );
        anyhow::ensure!(
            !self.repository.contains('@')
                && !self.repository.contains("://")
                && !self.repository.starts_with('/')
                && !self.repository.ends_with('/'),
            "OCI image repository is not a repository name"
        );
        anyhow::ensure!(
            self.repository.bytes().all(|byte| {
                byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-' | b'/' | b':')
            }),
            "OCI image repository contains an unsupported character"
        );
        anyhow::ensure!(
            !self
                .repository
                .split('/')
                .any(|segment| matches!(segment, "" | "." | "..")),
            "OCI image repository contains an unsafe path segment"
        );
        anyhow::ensure!(
            self.digest.algorithm() == DigestAlgorithm::Sha256,
            "OCI image digest must use sha256"
        );
        Ok(())
    }
}

/// Process invocation supplied directly to the container runtime.
///
/// This is deliberately argv-shaped instead of a shell command string. Valled
/// never needs to invoke a shell to start a service.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ServiceStartup {
    pub executable: String,
    #[serde(default)]
    pub arguments: Vec<String>,
}

impl ServiceStartup {
    pub fn validate(&self) -> anyhow::Result<()> {
        validate_argument("service executable", &self.executable, 512, false)?;
        anyhow::ensure!(
            !self.executable.chars().any(char::is_whitespace),
            "service executable must be one argv value"
        );
        anyhow::ensure!(
            self.arguments.len() <= 128,
            "service startup declares too many arguments"
        );
        for argument in &self.arguments {
            validate_argument("service argument", argument, 4_096, true)?;
        }
        Ok(())
    }
}

/// Internal HTTP surface used for health and invocation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ServiceHttpEndpoint {
    pub port: u16,
    pub liveness_path: String,
    pub readiness_path: String,
}

impl ServiceHttpEndpoint {
    pub fn validate(&self) -> anyhow::Result<()> {
        anyhow::ensure!(self.port > 0, "service HTTP port must be positive");
        validate_http_path("service liveness path", &self.liveness_path)?;
        validate_http_path("service readiness path", &self.readiness_path)?;
        Ok(())
    }
}

/// Connection families a native service may request from its deployment.
/// Credentials and endpoints remain in Valled-sealed resource instances; this
/// enum declares only the kinds that the signed service knows how to consume.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ServiceResourceKind {
    Minio,
    Postgres,
    Clickhouse,
    /// One pinned HTTP origin, its request headers and optional proxy. The
    /// origin is deployment configuration: jobs name a path under it, never a
    /// host or a credential.
    HttpTarget,
}

impl std::fmt::Display for ServiceResourceKind {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let name = match self {
            Self::Minio => "minio",
            Self::Postgres => "postgres",
            Self::Clickhouse => "clickhouse",
            Self::HttpTarget => "http_target",
        };
        formatter.write_str(name)
    }
}

/// Minimal immutable contract required to deploy one native Sact service.
///
/// Release signing is intentionally separate. This descriptor is the payload
/// a later `NativeServiceRelease` will sign and VGate will authorize.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NativeServiceDescriptor {
    pub service_id: ComponentId,
    pub version: ComponentVersion,
    pub image: OciImageReference,
    pub startup: ServiceStartup,
    pub http: ServiceHttpEndpoint,
    pub configuration_schema: ObjectRef,
    #[serde(default)]
    pub required_resources: BTreeSet<ServiceResourceKind>,
    #[serde(default)]
    pub accepts: BTreeSet<ContractId>,
    #[serde(default)]
    pub emits: BTreeSet<ContractId>,
    pub catalog: ComponentCatalog,
    /// The identity the service's runtime requires as `service_id` in its
    /// mounted configuration. Unset: the system id, which lets a service
    /// accept any instance name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runtime_service_id: Option<String>,
}

impl NativeServiceDescriptor {
    pub fn validate(&self) -> anyhow::Result<()> {
        self.image.validate()?;
        self.startup.validate()?;
        self.http.validate()?;
        anyhow::ensure!(
            self.configuration_schema.media_type() == SERVICE_CONFIGURATION_SCHEMA_MEDIA_TYPE,
            "service configuration schema must use {SERVICE_CONFIGURATION_SCHEMA_MEDIA_TYPE}"
        );
        anyhow::ensure!(
            self.configuration_schema.size_bytes() > 0,
            "service configuration schema is empty"
        );
        anyhow::ensure!(
            self.catalog.execution_mode == ComponentExecutionMode::Resident,
            "native service catalog execution mode must be resident"
        );
        self.catalog.validate(&self.accepts, &self.emits)
    }
}

/// The one path a Vworker calls on the Sact service beside it.
///
/// It is fixed for every native service, and that is the point: Vworker must
/// never learn that `vreader` reads and `vwriter` writes. A worker that
/// switched on a service id would have to be redeployed to add a third
/// service, and would be a place where orchestration logic could accumulate
/// inside the very component that is supposed to have none.
pub const NATIVE_SERVICE_INVOCATION_PATH: &str = "/v1/invoke";

/// The invocation contract's schema version. Both halves of the call carry it,
/// so a rolling upgrade that pairs mismatched images fails loudly at the first
/// job rather than quietly at the first unfamiliar field.
pub const NATIVE_SERVICE_PROTOCOL_VERSION: u32 = 1;

/// Largest transform definition document Valled will store or a service will
/// load. Definitions are small operator-authored JSON, not data.
pub const MAXIMUM_TRANSFORM_DEFINITION_BYTES: usize = 256 * 1024;
pub const TRANSFORM_DEFINITION_SCHEMA_VERSION: u32 = 1;
const MAXIMUM_TRANSFORM_SQL_BYTES: usize = 64 * 1024;
const MAXIMUM_TRANSFORM_IDENTIFIER_LENGTH: usize = 128;

/// One exact, immutable transform revision selected for a service job.
///
/// Valled resolves the active revision when the job is scheduled and pins its
/// digest here; activating another revision later never changes what a queued
/// job or its retries execute. The digest is BLAKE3 over the definition's
/// exact stored bytes, so the service can verify what it loaded rather than
/// trusting a catalog row.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TransformRef {
    pub id: String,
    pub revision: u32,
    pub digest: ContentDigest,
}

impl TransformRef {
    pub fn validate(&self) -> anyhow::Result<()> {
        validate_transform_identifier("transform id", &self.id)?;
        anyhow::ensure!(self.revision > 0, "transform revision must be positive");
        anyhow::ensure!(
            self.digest.algorithm() == DigestAlgorithm::Blake3,
            "transform digest must use blake3"
        );
        Ok(())
    }
}

/// The catalog scope a transform revision is registered in. A binding is
/// authorized for exactly one namespace; a job can only select transforms
/// inside it.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TransformNamespace {
    pub tenant_id: String,
    pub space_id: String,
}

impl TransformNamespace {
    pub fn validate(&self) -> anyhow::Result<()> {
        for (label, value) in [
            ("transform tenant id", &self.tenant_id),
            ("transform space id", &self.space_id),
        ] {
            validate_token(label, value)?;
            anyhow::ensure!(
                value.len() <= MAXIMUM_TRANSFORM_IDENTIFIER_LENGTH,
                "{label} is too long"
            );
        }
        Ok(())
    }
}

/// Operator-owned immutable definition, never supplied by a work envelope.
/// Schema 1 carries SQL (execution is adapter-owned); schema 2 carries a
/// declarative fact blueprint and cannot carry SQL.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TransformDefinition {
    pub schema_version: u32,
    pub id: String,
    pub revision: u32,
    pub input_contract: ContractId,
    pub output_contract: ContractId,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub sql: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fact_blueprint: Option<crate::fact_blueprints::FactBlueprint>,
    /// The label-based alternative to `fact_blueprint` for page-addressed
    /// document text. A schema 2 definition carries exactly one of them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label_mapping: Option<crate::label_mappings::LabelMapping>,
}

/// The typed capture input for document mappings that read acquisition fields.
pub const FACT_PROVENANCE_CONTRACT: &str = "target-capture-v1";

impl TransformDefinition {
    pub fn uses_fact_provenance(&self) -> bool {
        self.label_mapping
            .as_ref()
            .is_some_and(crate::label_mappings::LabelMapping::uses_provenance)
    }

    pub fn validate(&self) -> anyhow::Result<()> {
        if self.schema_version == 2 {
            anyhow::ensure!(self.sql.is_empty(), "fact definitions cannot carry SQL");
            validate_transform_identifier("transform id", &self.id)?;
            anyhow::ensure!(self.revision > 0, "transform revision must be positive");
            return match (&self.fact_blueprint, &self.label_mapping) {
                (Some(blueprint), None) => blueprint.validate(),
                (None, Some(mapping)) => mapping.validate(),
                _ => anyhow::bail!("fact definition requires exactly one of fact_blueprint or label_mapping"),
            };
        }
        anyhow::ensure!(
            self.schema_version == TRANSFORM_DEFINITION_SCHEMA_VERSION
                && self.fact_blueprint.is_none()
                && self.label_mapping.is_none(),
            "unsupported transform schema version or mixed definition modes"
        );
        validate_transform_identifier("transform id", &self.id)?;
        anyhow::ensure!(self.revision > 0, "transform revision must be positive");
        anyhow::ensure!(!self.sql.trim().is_empty(), "transform SQL is empty");
        anyhow::ensure!(
            self.sql.len() <= MAXIMUM_TRANSFORM_SQL_BYTES,
            "transform SQL is too large"
        );
        anyhow::ensure!(!self.sql.contains('\0'), "transform SQL contains NUL");
        Ok(())
    }
}

/// A definition parsed from, and bound to, its exact bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifiedTransformDefinition {
    pub digest: ContentDigest,
    pub definition: TransformDefinition,
}

impl VerifiedTransformDefinition {
    /// Parses one definition and digests the bytes it came from. Whitespace
    /// is significant: the digest names these bytes, not a normalized form.
    pub fn parse(bytes: &[u8]) -> anyhow::Result<Self> {
        anyhow::ensure!(!bytes.is_empty(), "transform definition is empty");
        anyhow::ensure!(
            bytes.len() <= MAXIMUM_TRANSFORM_DEFINITION_BYTES,
            "transform definition exceeds {MAXIMUM_TRANSFORM_DEFINITION_BYTES} bytes"
        );
        let definition: TransformDefinition = serde_json::from_slice(bytes)?;
        definition.validate()?;
        Ok(Self {
            digest: ContentDigest::blake3(blake3::hash(bytes).to_hex().to_string())?,
            definition,
        })
    }

    /// Re-parses stored bytes and refuses them unless they still hash to the
    /// digest they were recorded under.
    pub fn verify(bytes: &[u8], expected: &ContentDigest) -> anyhow::Result<Self> {
        anyhow::ensure!(
            expected.algorithm() == DigestAlgorithm::Blake3,
            "transform digest must use blake3"
        );
        let verified = Self::parse(bytes)?;
        anyhow::ensure!(
            verified.digest == *expected,
            "transform definition bytes do not match their digest"
        );
        Ok(verified)
    }

    pub fn reference(&self) -> TransformRef {
        TransformRef {
            id: self.definition.id.clone(),
            revision: self.definition.revision,
            digest: self.digest.clone(),
        }
    }

    pub fn matches(&self, reference: &TransformRef) -> bool {
        self.definition.id == reference.id
            && self.definition.revision == reference.revision
            && self.digest == reference.digest
    }
}

/// The grammar of a transform id, as a caller may name one.
pub fn validate_transform_id(value: &str) -> anyhow::Result<()> {
    validate_transform_identifier("transform id", value)
}

fn validate_transform_identifier(label: &str, value: &str) -> anyhow::Result<()> {
    anyhow::ensure!(
        !value.is_empty() && value.len() <= MAXIMUM_TRANSFORM_IDENTIFIER_LENGTH,
        "{label} must contain between 1 and {MAXIMUM_TRANSFORM_IDENTIFIER_LENGTH} characters"
    );
    anyhow::ensure!(
        value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-')),
        "{label} may contain only ASCII letters, digits, '.', '_', and '-'"
    );
    Ok(())
}

/// One unit of work, handed from Vworker to its colocated native service.
///
/// Everything here the service already had the authority to act on: the
/// binding was pinned by Valled, the inputs are immutable references the
/// worker authorized, and the identity travels in headers rather than in this
/// body — a caller that could name its own principal in a document a handler
/// deserializes would be authorizing itself.
///
/// What is deliberately absent matters as much: no NATS subject, no plan
/// location, no credential, no Valang, no SQL.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NativeServiceInvocation {
    pub schema_version: u32,
    pub job_id: String,
    /// The job's idempotency key, so a service that retries a commit can
    /// reconcile rather than repeat it.
    pub idempotency_key: String,
    pub execution: ExecutionContext,
    /// The deployment-pinned binding this work runs against. The service
    /// resolves it in its own plan and refuses anything it does not find.
    pub binding_id: String,
    pub inputs: Vec<TypedObjectRef>,
    /// The exact transform revision Valled pinned when it scheduled the job.
    /// Absent for services that do not execute catalog transforms.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transform: Option<TransformRef>,
}

impl NativeServiceInvocation {
    pub fn validate(&self) -> anyhow::Result<()> {
        anyhow::ensure!(
            self.schema_version == NATIVE_SERVICE_PROTOCOL_VERSION,
            "unsupported native service invocation schema version `{}`",
            self.schema_version
        );
        validate_token("job id", &self.job_id)?;
        validate_token("idempotency key", &self.idempotency_key)?;
        validate_token("component binding id", &self.binding_id)?;
        validate_token("execution id", &self.execution.execution_id)?;
        validate_token("trace id", &self.execution.trace_id)?;
        anyhow::ensure!(
            !self.inputs.is_empty(),
            "native service invocation has no inputs"
        );
        if let Some(transform) = &self.transform {
            transform.validate()?;
        }
        Ok(())
    }
}

/// What a native service produced.
///
/// Outputs are **references**, never bodies. A service that has already
/// written a result to object storage has no reason to stream it back through
/// Vworker only for Vworker to write it again, and a protocol that allowed it
/// would put every service's result size into the worker's memory budget.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NativeServiceResult {
    pub schema_version: u32,
    pub outputs: Vec<PublishedOutput>,
}

impl NativeServiceResult {
    pub fn validate(&self) -> anyhow::Result<()> {
        anyhow::ensure!(
            self.schema_version == NATIVE_SERVICE_PROTOCOL_VERSION,
            "unsupported native service result schema version `{}`",
            self.schema_version
        );
        // An ObjectRef has already validated its own store, bucket, key, and
        // digest during deserialization; what is left is the size, which a
        // caller uses to decide whether a binding's ceiling was respected.
        for output in &self.outputs {
            anyhow::ensure!(
                output.object.size_bytes() > 0,
                "native service returned an empty object for contract `{}`",
                output.contract.as_str()
            );
        }
        Ok(())
    }
}

/// The failure body every Sact service already returns, named here so Vworker
/// can decode it without depending on the Sact runtime.
///
/// `retryable` is the service's own disposition, and Vworker honors it within
/// the bounds its status-code mapping allows: a service may decline to be
/// retried, but it cannot talk a worker into retrying a 403.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NativeServiceFailure {
    #[serde(default)]
    pub request_id: Option<String>,
    pub code: String,
    pub message: String,
    #[serde(default)]
    pub retryable: bool,
}

impl std::fmt::Display for NativeServiceFailure {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.request_id {
            Some(request_id) => {
                write!(
                    formatter,
                    "{} ({}): {}",
                    self.code, request_id, self.message
                )
            }
            None => write!(formatter, "{}: {}", self.code, self.message),
        }
    }
}

fn validate_argument(
    label: &str,
    value: &str,
    maximum_length: usize,
    allow_empty: bool,
) -> anyhow::Result<()> {
    anyhow::ensure!(allow_empty || !value.is_empty(), "{label} is empty");
    anyhow::ensure!(value.len() <= maximum_length, "{label} is too long");
    anyhow::ensure!(
        !value.chars().any(char::is_control),
        "{label} contains a control character"
    );
    Ok(())
}

fn validate_http_path(label: &str, value: &str) -> anyhow::Result<()> {
    anyhow::ensure!(
        value.starts_with('/') && value.len() <= 256,
        "{label} must be an absolute path no longer than 256 characters"
    );
    anyhow::ensure!(
        !value.contains(['?', '#', '\\'])
            && !value
                .split('/')
                .any(|segment| matches!(segment, "." | "..")),
        "{label} contains an unsafe path component"
    );
    anyhow::ensure!(
        value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'/' | b'.' | b'_' | b'-')),
        "{label} contains an unsupported character"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        components::{ComponentCatalogKind, ComponentExecutionMode},
        objects::ContentDigest,
    };

    fn object(media_type: &str) -> anyhow::Result<ObjectRef> {
        ObjectRef::immutable(
            "primary",
            "valle-services",
            "schemas/vwriter/1.0.0/config.schema.json",
            ContentDigest::blake3("a".repeat(64))?,
            512,
            media_type,
        )
    }

    fn descriptor() -> anyhow::Result<NativeServiceDescriptor> {
        let accepts = BTreeSet::from([ContractId::declared("fact-candidates.ndjson")?]);
        let emits = BTreeSet::from([ContractId::declared("fact-candidates.written")?]);
        Ok(NativeServiceDescriptor {
            runtime_service_id: None,
            service_id: ComponentId::declared("vwriter")?,
            version: ComponentVersion::declared("1.0.0")?,
            image: OciImageReference::pinned(
                "registry.example/valle/vwriter",
                ContentDigest::sha256("b".repeat(64))?,
            )?,
            startup: ServiceStartup {
                executable: "vwriter".into(),
                arguments: vec!["serve".into()],
            },
            http: ServiceHttpEndpoint {
                port: 8080,
                liveness_path: "/health/live".into(),
                readiness_path: "/health/ready".into(),
            },
            configuration_schema: object(SERVICE_CONFIGURATION_SCHEMA_MEDIA_TYPE)?,
            required_resources: BTreeSet::from([
                ServiceResourceKind::Minio,
                ServiceResourceKind::Clickhouse,
            ]),
            accepts: accepts.clone(),
            emits: emits.clone(),
            catalog: ComponentCatalog::minimal(
                "catalog/vwriter",
                "Fact writer",
                "Writes fact candidates through pinned destination bindings.",
                ComponentCatalogKind::Service,
                ComponentExecutionMode::Resident,
                "writer",
                "facts",
                &accepts,
                &emits,
            ),
        })
    }

    #[test]
    fn native_service_descriptor_is_valid_and_round_trips() -> anyhow::Result<()> {
        let descriptor = descriptor()?;
        descriptor.validate()?;
        let encoded = serde_json::to_vec(&descriptor)?;
        let decoded: NativeServiceDescriptor = serde_json::from_slice(&encoded)?;
        assert_eq!(decoded, descriptor);
        assert_eq!(
            decoded.image.pinned_reference(),
            format!("registry.example/valle/vwriter@sha256:{}", "b".repeat(64))
        );
        Ok(())
    }

    #[test]
    fn native_service_image_must_use_a_sha256_digest() -> anyhow::Result<()> {
        let error = OciImageReference::pinned(
            "registry.example/valle/vwriter",
            ContentDigest::blake3("b".repeat(64))?,
        )
        .expect_err("a non-OCI digest must be rejected");
        assert!(error.to_string().contains("sha256"));
        Ok(())
    }

    #[test]
    fn service_catalog_must_be_resident_and_match_contracts() -> anyhow::Result<()> {
        let mut service = descriptor()?;
        service.catalog.execution_mode = ComponentExecutionMode::Job;
        assert!(service.validate().is_err());

        let mut service = descriptor()?;
        service.emits.clear();
        assert!(service.validate().is_err());
        Ok(())
    }

    fn transform_bytes() -> Vec<u8> {
        br#"{"schema_version":1,"id":"example-table","revision":2,"input_contract":"document","output_contract":"fact-candidate-v1","sql":"SELECT 1"}"#.to_vec()
    }

    #[test]
    fn a_transform_definition_is_bound_to_its_exact_bytes() -> anyhow::Result<()> {
        let bytes = transform_bytes();
        let verified = VerifiedTransformDefinition::parse(&bytes)?;
        assert_eq!(
            verified.digest.hex(),
            blake3::hash(&bytes).to_hex().as_str()
        );
        assert!(verified.matches(&verified.reference()));
        VerifiedTransformDefinition::verify(&bytes, &verified.digest)?;

        let mut reformatted = bytes.clone();
        reformatted.push(b'\n');
        assert!(VerifiedTransformDefinition::verify(&reformatted, &verified.digest).is_err());
        Ok(())
    }

    #[test]
    fn a_transform_definition_rejects_unknown_fields_and_bad_ids() {
        let unknown = br#"{"schema_version":1,"id":"x","revision":1,"input_contract":"document","output_contract":"fact-candidate-v1","sql":"SELECT 1","url":"http://x"}"#;
        assert!(VerifiedTransformDefinition::parse(unknown).is_err());
        let bad_id = br#"{"schema_version":1,"id":"../x","revision":1,"input_contract":"document","output_contract":"fact-candidate-v1","sql":"SELECT 1"}"#;
        assert!(VerifiedTransformDefinition::parse(bad_id).is_err());
        assert!(
            VerifiedTransformDefinition::parse(&vec![b' '; MAXIMUM_TRANSFORM_DEFINITION_BYTES + 1])
                .is_err()
        );
    }

    #[test]
    fn an_invocation_without_a_transform_keeps_its_wire_shape() -> anyhow::Result<()> {
        let invocation = NativeServiceInvocation {
            schema_version: NATIVE_SERVICE_PROTOCOL_VERSION,
            job_id: "job-1".into(),
            idempotency_key: "key-1".into(),
            execution: ExecutionContext::public("execution-1", "trace-1"),
            binding_id: "reader".into(),
            inputs: vec![TypedObjectRef {
                contract: ContractId::declared("document")?,
                object: object("application/json")?,
            }],
            transform: None,
        };
        let wire = serde_json::to_value(&invocation)?;
        assert!(wire.get("transform").is_none());
        let decoded: NativeServiceInvocation = serde_json::from_value(wire)?;
        assert_eq!(decoded, invocation);
        Ok(())
    }

    #[test]
    fn health_paths_cannot_carry_queries_or_parent_segments() -> anyhow::Result<()> {
        let mut descriptor = descriptor()?;
        descriptor.http.readiness_path = "/health/../admin".into();
        assert!(descriptor.validate().is_err());

        descriptor.http.readiness_path = "/health/ready?token=x".into();
        assert!(descriptor.validate().is_err());
        Ok(())
    }

    #[test]
    fn resource_kinds_keep_their_wire_names() -> anyhow::Result<()> {
        for (kind, name) in [
            (ServiceResourceKind::Minio, "minio"),
            (ServiceResourceKind::Postgres, "postgres"),
            (ServiceResourceKind::Clickhouse, "clickhouse"),
            (ServiceResourceKind::HttpTarget, "http_target"),
        ] {
            assert_eq!(serde_json::to_value(kind)?, name);
            assert_eq!(kind.to_string(), name);
            assert_eq!(
                serde_json::from_value::<ServiceResourceKind>(name.into())?,
                kind
            );
        }
        assert!(serde_json::from_value::<ServiceResourceKind>("http-target".into()).is_err());
        let kinds: BTreeSet<ServiceResourceKind> =
            serde_json::from_str(r#"["http_target","minio"]"#)?;
        assert_eq!(
            kinds,
            BTreeSet::from([ServiceResourceKind::Minio, ServiceResourceKind::HttpTarget])
        );
        Ok(())
    }
}
