use std::collections::BTreeMap;

use virlang::{DeclarationKind as Kind, ManifestDeclaration, VirlangManifest};

use crate::deploy::container::RetainedRole;

/// Validated deployment-facing view over a compiled Virlang manifest.
///
/// Keeping lookup and field extraction here prevents every deployment stage
/// from independently interpreting the generic manifest representation.
pub struct ManifestIndex<'a> {
    subsystem: &'a ManifestDeclaration,
    components: BTreeMap<&'a str, &'a ManifestDeclaration>,
    lanes: Vec<&'a ManifestDeclaration>,
    retained_roles: Vec<RetainedRole>,
}

impl<'a> ManifestIndex<'a> {
    pub fn new(manifest: &'a VirlangManifest) -> anyhow::Result<Self> {
        let subsystem = manifest
            .subsystem()
            .ok_or_else(|| anyhow::anyhow!("manifest contains no subsystem"))?;
        let components = manifest
            .declarations_of(Kind::Component)
            .map(|component| (component.id.as_str(), component))
            .collect();
        let lanes = manifest.declarations_of(Kind::Lane).collect::<Vec<_>>();
        anyhow::ensure!(!lanes.is_empty(), "manifest contains no deployable lanes");

        let retained_roles = manifest
            .declarations
            .iter()
            .filter_map(|declaration| match declaration.kind {
                Kind::Authority => Some(retained_role(declaration, "authority")),
                Kind::Projector => Some(retained_role(declaration, "projector")),
                _ => None,
            })
            .collect::<anyhow::Result<Vec<_>>>()?;

        Ok(Self {
            subsystem,
            components,
            lanes,
            retained_roles,
        })
    }

    pub fn subsystem_id(&self) -> &str {
        &self.subsystem.id
    }

    pub fn scope(&self) -> anyhow::Result<&str> {
        required_text(self.subsystem, "scope")
    }

    pub fn lanes(&self) -> impl Iterator<Item = &'a ManifestDeclaration> + '_ {
        self.lanes.iter().copied()
    }

    pub fn component(&self, id: &str) -> anyhow::Result<&'a ManifestDeclaration> {
        self.components
            .get(id)
            .copied()
            .ok_or_else(|| anyhow::anyhow!("component `{id}` is not declared in the manifest"))
    }

    pub fn retained_roles(&self) -> &[RetainedRole] {
        &self.retained_roles
    }
}

fn retained_role(declaration: &ManifestDeclaration, kind: &str) -> anyhow::Result<RetainedRole> {
    Ok(RetainedRole {
        id: declaration.id.clone(),
        kind: kind.into(),
        minimum_replicas: 1,
        maximum_replicas: required_number(declaration, "partitions")?,
    })
}

pub fn required_text<'a>(
    declaration: &'a ManifestDeclaration,
    field: &str,
) -> anyhow::Result<&'a str> {
    declaration
        .text(field)
        .ok_or_else(|| anyhow::anyhow!("{} has no text field `{field}`", declaration.id))
}

pub fn required_number(declaration: &ManifestDeclaration, field: &str) -> anyhow::Result<u32> {
    declaration
        .number(field)
        .ok_or_else(|| anyhow::anyhow!("{} has no integer field `{field}`", declaration.id))
}

pub fn list<'a>(declaration: &'a ManifestDeclaration, field: &str) -> &'a [String] {
    declaration.list(field).unwrap_or_default()
}
