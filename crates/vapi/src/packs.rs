//! Application assembly of packs into VAPI.
//!
//! Pack manifests are compiled in: this is the one place that links the
//! platform to the packs it serves. A pack contributes native services by
//! naming them; the descriptors themselves come from the same configured set
//! Valled deploys from (`VAPI_NATIVE_SERVICE_DESCRIPTORS_FILE`, the JSON array
//! Valled reads from `VALLED_NATIVE_SERVICE_DESCRIPTORS_JSON`). VAPI therefore
//! never holds a second copy of a service's catalog metadata or schema.

use std::collections::BTreeMap;

use anyhow::Context;
use valle_core::{
    packs::{BlueprintTemplate, PackManifest},
    services::NativeServiceDescriptor,
};

use crate::catalog::CatalogRelease;

const BUILT_IN: &[(&str, &str)] = &[
    (
        "packs/sensing-array/pack.json",
        include_str!("../../../packs/sensing-array/pack.json"),
    ),
    (
        "packs/investigation/pack.json",
        include_str!("../../../packs/investigation/pack.json"),
    ),
];

#[derive(Debug, Default)]
pub struct PackRegistry {
    packs: Vec<PackManifest>,
    native: BTreeMap<String, CatalogRelease>,
    /// Required services the configured descriptor set does not provide, as
    /// `(pack id, service@version)`. Reported, never invented.
    missing: Vec<(String, String)>,
}

impl PackRegistry {
    /// The compiled-in packs, resolved against `descriptors`.
    pub fn built_in(descriptors: &[NativeServiceDescriptor]) -> anyhow::Result<Self> {
        let manifests = BUILT_IN
            .iter()
            .map(|(path, json)| {
                let manifest: PackManifest =
                    serde_json::from_str(json).with_context(|| format!("{path} is invalid"))?;
                manifest
                    .validate()
                    .with_context(|| format!("{path} is invalid"))?;
                Ok(manifest)
            })
            .collect::<anyhow::Result<Vec<_>>>()?;
        Self::assemble(manifests, descriptors)
    }

    pub fn from_env() -> anyhow::Result<Self> {
        let descriptors = match std::env::var("VAPI_NATIVE_SERVICE_DESCRIPTORS_FILE") {
            Ok(path) => {
                let bytes = std::fs::read(&path)
                    .with_context(|| format!("could not read native descriptors from {path}"))?;
                serde_json::from_slice(&bytes)
                    .with_context(|| format!("{path} is not a native descriptor array"))?
            }
            Err(_) => Vec::new(),
        };
        let registry = Self::built_in(&descriptors)?;
        for (pack, service) in &registry.missing {
            tracing::warn!(
                pack,
                service,
                "pack capability is not in the configured native descriptor set; it will not appear in the catalog"
            );
        }
        Ok(registry)
    }

    pub fn assemble(
        packs: Vec<PackManifest>,
        descriptors: &[NativeServiceDescriptor],
    ) -> anyhow::Result<Self> {
        let mut native: BTreeMap<String, CatalogRelease> = BTreeMap::new();
        let mut missing = Vec::new();
        for pack in &packs {
            for requirement in &pack.native_services {
                let tag = format!("pack:{}", pack.pack_id);
                let Some(descriptor) = descriptors.iter().find(|descriptor| {
                    descriptor.service_id == requirement.service_id
                        && descriptor.version == requirement.version
                }) else {
                    missing.push((
                        pack.pack_id.clone(),
                        format!(
                            "{}@{}",
                            requirement.service_id.as_str(),
                            requirement.version.as_str()
                        ),
                    ));
                    continue;
                };
                descriptor.validate().with_context(|| {
                    format!(
                        "native descriptor `{}` required by pack `{}` is invalid",
                        descriptor.service_id.as_str(),
                        pack.pack_id
                    )
                })?;
                match native
                    .entry(descriptor.service_id.as_str().to_owned())
                    .or_insert_with(|| CatalogRelease::NativeService {
                        descriptor: descriptor.clone(),
                        packs: Vec::new(),
                    }) {
                    CatalogRelease::NativeService { descriptor: held, packs } => {
                        anyhow::ensure!(
                            held.version == descriptor.version,
                            "packs require two versions of `{}`",
                            descriptor.service_id.as_str()
                        );
                        if !packs.contains(&tag) {
                            packs.push(tag);
                        }
                    }
                    CatalogRelease::Component(_) => unreachable!("only native entries are held"),
                }
            }
        }
        Ok(Self {
            packs,
            native,
            missing,
        })
    }

    pub fn packs(&self) -> &[PackManifest] {
        &self.packs
    }

    /// Native services contributed by the loaded packs, keyed by service id.
    pub fn native_releases(&self) -> &BTreeMap<String, CatalogRelease> {
        &self.native
    }

    pub fn missing(&self) -> &[(String, String)] {
        &self.missing
    }

    pub fn template(&self, pack_id: &str, template_id: &str) -> Option<&BlueprintTemplate> {
        self.packs
            .iter()
            .find(|pack| pack.pack_id == pack_id)?
            .templates
            .iter()
            .find(|template| template.template_id == template_id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vrf() -> NativeServiceDescriptor {
        let mut descriptor = crate::catalog::test_native_receiver();
        descriptor.service_id = valle_core::components::ComponentId::declared("sact.vrf").unwrap();
        descriptor.catalog.reference = "catalog/vrf".into();
        descriptor
    }

    #[test]
    fn the_built_in_sensing_pack_registers_vrf_from_the_configured_descriptors() {
        let registry = PackRegistry::built_in(&[vrf()]).unwrap();
        let release = &registry.native_releases()["sact.vrf"];
        assert_eq!(release.catalog().reference, "catalog/vrf");
        let CatalogRelease::NativeService { packs, .. } = release else {
            panic!("pack services are native releases");
        };
        assert_eq!(packs, &vec!["pack:sensing-array".to_owned()]);
        assert_eq!(
            registry.missing(),
            &[
                ("investigation".to_owned(), "sact.vextract@0.2.0".to_owned()),
                ("investigation".to_owned(), "sact.vhttp@0.1.0".to_owned()),
                ("investigation".to_owned(), "sact.vwriter@0.2.0".to_owned()),
            ]
        );
        assert!(
            registry
                .template("sensing-array", "rf-bounded-capture")
                .is_some()
        );
    }

    #[test]
    fn a_pack_service_absent_from_the_descriptor_set_is_reported_not_invented() {
        let registry = PackRegistry::built_in(&[]).unwrap();
        assert!(registry.native_releases().is_empty());
        assert_eq!(
            registry.missing(),
            &[
                ("sensing-array".to_owned(), "sact.vrf@0.1.0".to_owned()),
                ("investigation".to_owned(), "sact.vextract@0.2.0".to_owned()),
                ("investigation".to_owned(), "sact.vhttp@0.1.0".to_owned()),
                ("investigation".to_owned(), "sact.vwriter@0.2.0".to_owned()),
            ]
        );
    }
}
