use std::collections::BTreeMap;

use virlang::{
    ComponentBinding, ComponentManifest, ComponentType, Scope, SubsystemManifest, VirlangManifest,
};

use crate::deploy::container::RetainedRole;

/// Deployment-facing view over Virlang's component/subsystem manifest.
/// Only components bound by the subsystem are visible to lowering.
pub struct ManifestIndex<'a> {
    subsystem: &'a SubsystemManifest,
    components: BTreeMap<&'a str, &'a ComponentManifest>,
    runnable: Vec<(&'a ComponentBinding, &'a ComponentManifest)>,
    retained_roles: Vec<RetainedRole>,
}

impl<'a> ManifestIndex<'a> {
    pub fn new(manifest: &'a VirlangManifest) -> anyhow::Result<Self> {
        anyhow::ensure!(
            manifest.subsystems.len() == 1,
            "deployment manifests must contain exactly one subsystem"
        );
        let subsystem = &manifest.subsystems[0];
        let components = manifest
            .components
            .iter()
            .map(|c| (c.id.as_str(), c))
            .collect::<BTreeMap<_, _>>();
        let mut runnable = Vec::new();
        let mut retained_roles = Vec::new();
        for binding in &subsystem.components {
            let component = components
                .get(binding.component.as_str())
                .copied()
                .ok_or_else(|| {
                    anyhow::anyhow!(
                        "component `{}` is not declared in the manifest",
                        binding.component
                    )
                })?;
            anyhow::ensure!(
                component.version == binding.version,
                "component `{}` binding version does not match its manifest",
                component.id
            );
            match component.component_type {
                ComponentType::Worker | ComponentType::Fact => runnable.push((binding, component)),
                ComponentType::Authority | ComponentType::Projection => {
                    retained_roles.push(RetainedRole {
                        id: component.id.clone(),
                        kind: component
                            .component_type
                            .folder()
                            .trim_end_matches('s')
                            .into(),
                        minimum_replicas: configured_number(component, "minimum_replicas", 1)?,
                        maximum_replicas: configured_number(component, "maximum_replicas", 1)?,
                    })
                }
            }
        }
        anyhow::ensure!(
            !runnable.is_empty(),
            "subsystem contains no worker or fact components"
        );
        Ok(Self {
            subsystem,
            components,
            runnable,
            retained_roles,
        })
    }

    pub fn subsystem_id(&self) -> &str {
        &self.subsystem.id
    }
    pub fn scope(&self) -> Scope {
        self.subsystem.scope
    }
    pub fn runnable_components(
        &self,
    ) -> impl Iterator<Item = (&'a ComponentBinding, &'a ComponentManifest)> + '_ {
        self.runnable.iter().copied()
    }
    pub fn component(&self, id: &str) -> anyhow::Result<&'a ComponentManifest> {
        self.components
            .get(id)
            .copied()
            .ok_or_else(|| anyhow::anyhow!("component `{id}` is not declared in the manifest"))
    }
    pub fn retained_roles(&self) -> &[RetainedRole] {
        &self.retained_roles
    }
}

pub fn configured_number(
    component: &ComponentManifest,
    field: &str,
    default: u32,
) -> anyhow::Result<u32> {
    let Some(value) = component.configuration.get(field) else {
        return Ok(default);
    };
    let parsed = value.trim().trim_matches('"').parse::<u32>()?;
    anyhow::ensure!(parsed > 0, "{} has a non-positive `{field}`", component.id);
    Ok(parsed)
}

pub fn configured_text<'a>(component: &'a ComponentManifest, field: &str) -> Option<&'a str> {
    component
        .configuration
        .get(field)
        .map(|v| v.trim().trim_matches('"'))
}
