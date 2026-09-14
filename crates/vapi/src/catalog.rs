//! Projection of VGate's signed component releases into the builder catalog.
//!
//! VAPI owns no component inventory. VGate returns current, active releases;
//! the immutable catalog metadata inside each signed descriptor is enough to
//! draw, validate, and lower a composition.

use valang::{CompileOptions, LanguageProfile};
use valle_core::components::{
    ComponentCatalogKind, ComponentPort, ConfigurationApplyMode, ConfigurationField,
    ConfigurationKind,
};
use valle_core::releases::ComponentRelease;

use crate::{
    proto::{
        CatalogEntry, Port as ProtoPort, SettingApplyMode, SettingField as ProtoSettingField,
        SettingKind, SymbolKind,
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
        version: release.version.clone(),
        tags: metadata.tags.iter().cloned().collect(),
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
        multiple: port.multiple,
        description: port.description.clone(),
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
        default_value: field.default_value.as_ref().map(json_to_prost_value),
        sensitive: field.sensitive,
        apply_mode: apply_mode(field.apply_mode) as i32,
    }
}

fn apply_mode(mode: ConfigurationApplyMode) -> SettingApplyMode {
    match mode {
        ConfigurationApplyMode::Invocation => SettingApplyMode::Invocation,
        ConfigurationApplyMode::Startup => SettingApplyMode::Startup,
        ConfigurationApplyMode::Deployment => SettingApplyMode::Deployment,
    }
}

/// Configuration defaults are declared as plain JSON on the signed release
/// (text, number, bool, or a list of strings — see
/// `valle_core::components::validate_configuration_value`), so this only
/// needs to cover those shapes; anything else becomes protobuf null rather
/// than panicking on a signed value this crate does not control.
fn json_to_prost_value(value: &serde_json::Value) -> prost_types::Value {
    use prost_types::value::Kind;

    let kind = match value {
        serde_json::Value::Null => Kind::NullValue(0),
        serde_json::Value::Bool(flag) => Kind::BoolValue(*flag),
        serde_json::Value::Number(number) => Kind::NumberValue(number.as_f64().unwrap_or(0.0)),
        serde_json::Value::String(text) => Kind::StringValue(text.clone()),
        serde_json::Value::Array(items) => Kind::ListValue(prost_types::ListValue {
            values: items.iter().map(json_to_prost_value).collect(),
        }),
        serde_json::Value::Object(_) => Kind::NullValue(0),
    };
    prost_types::Value { kind: Some(kind) }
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

    /// A port that accepts (or produces) more than one link at once — e.g.
    /// a store fed by several compilers.
    fn multi_port(name: &str, label: &str, contract_id: &str, required: bool) -> ComponentPort {
        ComponentPort {
            multiple: true,
            ..port(name, label, contract_id, required)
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

    fn setting_with_default(
        name: &str,
        label: &str,
        kind: ConfigurationKind,
        description: &str,
        default_value: serde_json::Value,
    ) -> ConfigurationField {
        ConfigurationField {
            default_value: Some(default_value),
            ..setting(name, label, kind, false, description, &[])
        }
    }

    fn sensitive_setting(name: &str, label: &str, description: &str) -> ConfigurationField {
        ConfigurationField {
            sensitive: true,
            ..setting(
                name,
                label,
                ConfigurationKind::Text,
                false,
                description,
                &[],
            )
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
                sensitive_setting(
                    "api_key",
                    "EDGAR API key",
                    "Only needed for the elevated-rate-limit tier.",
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
            id: "virgil:filing-review",
            reference: "catalog/filing-review",
            label: "Filing review",
            description: "Pairs records with their source text for review.",
            kind: ComponentCatalogKind::Indexer,
            mode: ComponentExecutionMode::Job,
            role: "indexer",
            pool: "documents",
            // Two inputs from the same upstream extractor, exercising
            // distinct port pairs between the same pair of symbols.
            inputs: vec![
                port("records", "Records", "financial.records", true),
                port("text", "Source text", "document.text", true),
            ],
            outputs: vec![],
            configuration: vec![],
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
            inputs: vec![multi_port("facts", "Facts", "facts", true)],
            outputs: vec![],
            configuration: vec![setting_with_default(
                "retention_days",
                "Retention (days)",
                ConfigurationKind::Number,
                "How long superseded facts stay readable.",
                serde_json::json!(90),
            )],
        },
        TestSpec {
            id: "virgil:relay",
            reference: "catalog/relay",
            label: "Relay",
            description: "Test-only fixture whose input and output share a contract, so two of them can be wired into a cycle.",
            kind: ComponentCatalogKind::Service,
            mode: ComponentExecutionMode::Job,
            role: "service",
            pool: "misc",
            inputs: vec![port("in", "In", "relay.signal", true)],
            outputs: vec![port("out", "Out", "relay.signal", false)],
            configuration: vec![],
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
        release.version = "2.3.1".into();
        release.descriptor.catalog.tags.insert("sec".into());
        release.descriptor.catalog.tags.insert("filings".into());

        let entries = entries(&components);
        let entry = entries
            .iter()
            .find(|entry| entry.r#ref == "catalog/sec-edgar-target")
            .unwrap();
        assert_eq!(entry.label, "Current SEC watcher");
        assert_eq!(entry.summary, "Metadata supplied by VGate.");
        assert_eq!(entry.produces[0].carries, "filing.documents");
        assert_eq!(entry.version, "2.3.1");
        assert_eq!(entry.tags, vec!["filings".to_owned(), "sec".to_owned()]);

        let sensitive_field = entry
            .settings
            .iter()
            .find(|field| field.name == "api_key")
            .expect("sensitive setting is projected");
        assert!(sensitive_field.sensitive);
        assert!(sensitive_field.default_value.is_none());
    }

    #[test]
    fn catalog_port_cardinality_and_setting_defaults_are_projected() {
        let components = test_component_map();
        let entries = entries(&components);

        let fact_store = entries
            .iter()
            .find(|entry| entry.r#ref == "catalog/fact-store")
            .unwrap();
        assert!(
            fact_store.consumes[0].multiple,
            "a store fed by many compilers must expose multiple: true"
        );
        let retention = fact_store
            .settings
            .iter()
            .find(|field| field.name == "retention_days")
            .unwrap();
        assert_eq!(
            retention.default_value,
            Some(prost_types::Value {
                kind: Some(prost_types::value::Kind::NumberValue(90.0))
            })
        );

        let fact_compiler = entries
            .iter()
            .find(|entry| entry.r#ref == "catalog/fact-compiler")
            .unwrap();
        assert!(
            !fact_compiler.consumes[0].multiple,
            "a fact compiler's records input stays single-fed by default"
        );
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
