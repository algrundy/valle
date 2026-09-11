//! Projection of VGate's signed component releases into the builder catalog.
//!
//! VAPI owns no component inventory. VGate returns current, active releases;
//! the immutable catalog metadata inside each signed descriptor is enough to
//! draw, validate, and lower a composition.

use valang::{CompileOptions, LanguageProfile};
use valle_core::components::{
    ComponentCatalogKind, ComponentPort, ConfigurationField, ConfigurationKind,
};
use valle_core::releases::ComponentRelease;

use crate::{
    proto::{
        CatalogEntry, Port as ProtoPort, SettingField as ProtoSettingField, SettingKind, SymbolKind,
    },
    vgate::ComponentMap,
};

pub type Port = ComponentPort;
pub type SettingField = ConfigurationField;

pub fn entries(components: &ComponentMap) -> Vec<CatalogEntry> {
    let mut entries: Vec<_> = components.values().map(to_proto).collect();
    entries.sort_by(|left, right| {
        left.label
            .cmp(&right.label)
            .then(left.r#ref.cmp(&right.r#ref))
    });
    entries
}

pub fn find<'a>(reference: &str, components: &'a ComponentMap) -> Option<&'a ComponentRelease> {
    components
        .values()
        .find(|release| release.descriptor.catalog.reference == reference)
}

pub fn component_reference(release: &ComponentRelease) -> String {
    format!("{}@{}", release.component_id, release.version)
}

pub fn digest_with_components(components: &ComponentMap) -> String {
    let mut hasher = blake3::Hasher::new();
    for release in components.values() {
        // BTreeMap/BTreeSet fields make this deterministic. Hash the complete
        // release so presentation, ports, configuration, version, and object
        // identity all invalidate a stale palette.
        let bytes = serde_json::to_vec(release).expect("ComponentRelease always serializes");
        hasher.update(&bytes);
    }
    hasher.finalize().to_hex().to_string()
}

pub fn compile_options() -> CompileOptions {
    CompileOptions::system(LanguageProfile::Valle)
}

fn to_proto(release: &ComponentRelease) -> CatalogEntry {
    let metadata = &release.descriptor.catalog;
    CatalogEntry {
        r#ref: metadata.reference.clone(),
        label: metadata.display_name.clone(),
        summary: metadata.description.clone(),
        kind: symbol_kind(metadata.kind) as i32,
        consumes: metadata.inputs.iter().map(port).collect(),
        produces: metadata.outputs.iter().map(port).collect(),
        settings: metadata.configuration.iter().map(setting).collect(),
        available: true,
        unavailable_reason: String::new(),
    }
}

fn symbol_kind(kind: ComponentCatalogKind) -> SymbolKind {
    match kind {
        ComponentCatalogKind::Target => SymbolKind::Target,
        ComponentCatalogKind::Extractor => SymbolKind::Extractor,
        ComponentCatalogKind::Fact => SymbolKind::Fact,
        ComponentCatalogKind::Indexer => SymbolKind::Indexer,
        ComponentCatalogKind::Service => SymbolKind::Service,
    }
}

pub fn declared_symbol_kind(release: &ComponentRelease) -> SymbolKind {
    symbol_kind(release.descriptor.catalog.kind)
}

fn port(port: &ComponentPort) -> ProtoPort {
    ProtoPort {
        name: port.name.clone(),
        label: port.label.clone(),
        // Compatibility is a contract identity, not presentation prose.
        carries: port.contract.as_str().to_owned(),
        required: port.required,
    }
}

fn setting(field: &ConfigurationField) -> ProtoSettingField {
    ProtoSettingField {
        name: field.name.clone(),
        label: field.label.clone(),
        kind: setting_kind(field.kind) as i32,
        required: field.required,
        help: field.description.clone(),
        choices: field.choices.clone(),
    }
}

fn setting_kind(kind: ConfigurationKind) -> SettingKind {
    match kind {
        ConfigurationKind::Text => SettingKind::Text,
        ConfigurationKind::Number => SettingKind::Number,
        ConfigurationKind::Toggle => SettingKind::Toggle,
        ConfigurationKind::Choice => SettingKind::Choice,
        ConfigurationKind::TextList => SettingKind::TextList,
    }
}

#[cfg(test)]
pub fn test_component_map() -> ComponentMap {
    use std::collections::BTreeSet;

    use valle_core::{
        components::{
            AbiVersion, ComponentCatalog, ComponentDescriptor, ComponentExecutionMode, ComponentId,
            ComponentVersion, ConfigurationApplyMode, ContractId, WIT_CONTRACT_MEDIA_TYPE,
        },
        objects::{ContentDigest, ObjectRef, SignedObjectRef},
        releases::{COMPONENT_DESCRIPTOR_PAYLOAD_KIND, COMPONENT_DESCRIPTOR_SCHEMA_VERSION},
    };

    #[derive(Clone)]
    struct TestSpec {
        id: &'static str,
        reference: &'static str,
        label: &'static str,
        description: &'static str,
        kind: ComponentCatalogKind,
        mode: ComponentExecutionMode,
        role: &'static str,
        pool: &'static str,
        inputs: Vec<ComponentPort>,
        outputs: Vec<ComponentPort>,
        configuration: Vec<ConfigurationField>,
    }

    fn contract(value: &str) -> ContractId {
        ContractId::declared(value).unwrap()
    }

    fn port(name: &str, label: &str, contract_id: &str, required: bool) -> ComponentPort {
        ComponentPort {
            name: name.into(),
            label: label.into(),
            description: String::new(),
            contract: contract(contract_id),
            required,
            multiple: false,
        }
    }

    fn setting(
        name: &str,
        label: &str,
        kind: ConfigurationKind,
        required: bool,
        description: &str,
        choices: &[&str],
    ) -> ConfigurationField {
        ConfigurationField {
            name: name.into(),
            label: label.into(),
            description: description.into(),
            kind,
            required,
            default_value: None,
            choices: choices.iter().map(|choice| (*choice).into()).collect(),
            sensitive: false,
            apply_mode: ConfigurationApplyMode::Invocation,
        }
    }

    fn object(key: String, digest: char, media_type: &str) -> ObjectRef {
        ObjectRef::immutable(
            "primary",
            "valle-components",
            key,
            ContentDigest::blake3(digest.to_string().repeat(64)).unwrap(),
            1,
            media_type,
        )
        .unwrap()
    }

    let specs = vec![
        TestSpec {
            id: "virgil:sec-edgar-target",
            reference: "catalog/sec-edgar-target",
            label: "SEC filings",
            description: "Watches EDGAR for new filings by the companies you track.",
            kind: ComponentCatalogKind::Target,
            mode: ComponentExecutionMode::Job,
            role: "target",
            pool: "network",
            inputs: vec![],
            outputs: vec![port("documents", "Documents", "filing.documents", false)],
            configuration: vec![
                setting(
                    "forms",
                    "Forms",
                    ConfigurationKind::TextList,
                    true,
                    "Which filing forms to collect, e.g. 10-K.",
                    &[],
                ),
                setting(
                    "companies",
                    "Companies",
                    ConfigurationKind::TextList,
                    false,
                    "Leave empty to follow every company in the space.",
                    &[],
                ),
            ],
        },
        TestSpec {
            id: "virgil:sec-filing-extractor",
            reference: "catalog/filing-extractor",
            label: "Extract 10-K",
            description: "Pulls structured financial records out of a filing.",
            kind: ComponentCatalogKind::Extractor,
            mode: ComponentExecutionMode::Job,
            role: "extractor",
            pool: "documents",
            inputs: vec![port("documents", "Documents", "filing.documents", true)],
            outputs: vec![
                port("records", "Records", "financial.records", false),
                port("text", "Searchable text", "document.text", false),
            ],
            configuration: vec![setting(
                "sections",
                "Sections",
                ConfigurationKind::TextList,
                false,
                "Restrict extraction to named sections.",
                &[],
            )],
        },
        TestSpec {
            id: "virgil:fact-compiler",
            reference: "catalog/fact-compiler",
            label: "Annual revenue",
            description: "Turns extracted records into a cited, durable claim.",
            kind: ComponentCatalogKind::Fact,
            mode: ComponentExecutionMode::Job,
            role: "fact-compiler",
            pool: "facts",
            inputs: vec![port("records", "Records", "financial.records", true)],
            outputs: vec![port("facts", "Facts", "facts", false)],
            configuration: vec![
                setting(
                    "concept",
                    "Concept",
                    ConfigurationKind::Text,
                    true,
                    "The reported concept this fact is built from.",
                    &[],
                ),
                setting(
                    "identity",
                    "Identity",
                    ConfigurationKind::TextList,
                    true,
                    "Fields that make one fact distinct from another.",
                    &[],
                ),
            ],
        },
        TestSpec {
            id: "virgil:tantivy-indexer",
            reference: "catalog/text-indexer",
            label: "Filing index",
            description: "Makes document text searchable.",
            kind: ComponentCatalogKind::Indexer,
            mode: ComponentExecutionMode::Job,
            role: "indexer",
            pool: "search",
            inputs: vec![port("text", "Text", "document.text", true)],
            outputs: vec![port("index", "Index", "search.index", false)],
            configuration: vec![setting(
                "analyzer",
                "Analyzer",
                ConfigurationKind::Choice,
                false,
                "How text is tokenised before indexing.",
                &["standard", "english", "raw"],
            )],
        },
        TestSpec {
            id: "virgil:fact-store",
            reference: "catalog/fact-store",
            label: "Fact store",
            description: "Keeps compiled facts queryable. Stays running.",
            kind: ComponentCatalogKind::Service,
            mode: ComponentExecutionMode::Resident,
            role: "service",
            pool: "facts",
            inputs: vec![port("facts", "Facts", "facts", true)],
            outputs: vec![],
            configuration: vec![setting(
                "retention_days",
                "Retention (days)",
                ConfigurationKind::Number,
                false,
                "How long superseded facts stay readable.",
                &[],
            )],
        },
        TestSpec {
            id: "virgil:tantivy-service",
            reference: "catalog/tantivy",
            label: "Tantivy",
            description: "Serves search over an index. Stays running.",
            kind: ComponentCatalogKind::Service,
            mode: ComponentExecutionMode::Resident,
            role: "service",
            pool: "search",
            inputs: vec![port("index", "Index", "search.index", true)],
            outputs: vec![],
            configuration: vec![],
        },
    ];

    specs
        .into_iter()
        .enumerate()
        .map(|(index, spec)| {
            let digest = char::from_digit((index + 1) as u32, 16).unwrap();
            let accepts = spec
                .inputs
                .iter()
                .map(|port| port.contract.clone())
                .collect();
            let emits = spec
                .outputs
                .iter()
                .map(|port| port.contract.clone())
                .collect();
            let release = ComponentRelease {
                component_id: spec.id.into(),
                version: "1.0.0".into(),
                descriptor_ref: SignedObjectRef {
                    payload_kind: COMPONENT_DESCRIPTOR_PAYLOAD_KIND.into(),
                    schema_version: COMPONENT_DESCRIPTOR_SCHEMA_VERSION,
                    object: object(
                        format!("descriptors/{}/1.0.0.json", spec.id),
                        digest,
                        "application/json",
                    ),
                    signing_key_id: "development".into(),
                    signature: vec![1; 64],
                },
                descriptor: ComponentDescriptor {
                    component_id: ComponentId::declared(spec.id).unwrap(),
                    version: ComponentVersion::declared("1.0.0").unwrap(),
                    abi: AbiVersion::declared("valle:vact@1.0.0").unwrap(),
                    wit_contract: object(
                        format!("wit/{}/1.0.0.wit", spec.id),
                        digest,
                        WIT_CONTRACT_MEDIA_TYPE,
                    ),
                    artifact: object(
                        format!("wasm/{}/1.0.0.wasm", spec.id),
                        digest,
                        "application/wasm+component",
                    ),
                    accepts,
                    emits,
                    required_capabilities: BTreeSet::new(),
                    default_limits: None,
                    catalog: ComponentCatalog {
                        reference: spec.reference.into(),
                        display_name: spec.label.into(),
                        description: spec.description.into(),
                        kind: spec.kind,
                        execution_mode: spec.mode,
                        role: spec.role.into(),
                        default_pool: spec.pool.into(),
                        inputs: spec.inputs,
                        outputs: spec.outputs,
                        configuration: spec.configuration,
                        tags: BTreeSet::new(),
                    },
                },
            };
            (spec.id.into(), release)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_entries_are_projected_from_release_metadata() {
        let mut components = test_component_map();
        let release = components.get_mut("virgil:sec-edgar-target").unwrap();
        release.descriptor.catalog.display_name = "Current SEC watcher".into();
        release.descriptor.catalog.description = "Metadata supplied by VGate.".into();

        let entries = entries(&components);
        let entry = entries
            .iter()
            .find(|entry| entry.r#ref == "catalog/sec-edgar-target")
            .unwrap();
        assert_eq!(entry.label, "Current SEC watcher");
        assert_eq!(entry.summary, "Metadata supplied by VGate.");
        assert_eq!(entry.produces[0].carries, "filing.documents");
    }

    #[test]
    fn catalog_digest_changes_when_signed_metadata_changes() {
        let components = test_component_map();
        let before = digest_with_components(&components);
        let mut changed = components.clone();
        changed
            .get_mut("virgil:sec-edgar-target")
            .unwrap()
            .descriptor
            .catalog
            .description = "Changed".into();
        assert_ne!(before, digest_with_components(&changed));
    }
}
