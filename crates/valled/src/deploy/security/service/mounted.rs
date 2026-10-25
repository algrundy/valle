use std::collections::{BTreeMap, BTreeSet};

use async_trait::async_trait;

use zeroize::Zeroizing;

use crate::{
    deploy::security::{
        aux::{configured_resource, validate_component_key, validate_token},
        proto::{
            ConfiguredServiceResource, SERVICE_RESOURCE_DOCUMENT_SCHEMA_VERSION, ServiceIdentity,
            ServiceResourceDocument, ServiceResourceProvider, ServiceResourceSecret,
        },
    },
    proto::{deploy::DeploymentPlan, security::VworkerServiceConfig},
};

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
