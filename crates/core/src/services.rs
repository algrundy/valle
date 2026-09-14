use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use crate::{
    components::{
        ComponentCatalog, ComponentExecutionMode, ComponentId, ComponentVersion, ContractId,
    },
    objects::{ContentDigest, DigestAlgorithm, ObjectRef},
};

pub const SERVICE_CONFIGURATION_SCHEMA_MEDIA_TYPE: &str = "application/schema+json";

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
}

impl std::fmt::Display for ServiceResourceKind {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let name = match self {
            Self::Minio => "minio",
            Self::Postgres => "postgres",
            Self::Clickhouse => "clickhouse",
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

    #[test]
    fn health_paths_cannot_carry_queries_or_parent_segments() -> anyhow::Result<()> {
        let mut descriptor = descriptor()?;
        descriptor.http.readiness_path = "/health/../admin".into();
        assert!(descriptor.validate().is_err());

        descriptor.http.readiness_path = "/health/ready?token=x".into();
        assert!(descriptor.validate().is_err());
        Ok(())
    }
}
