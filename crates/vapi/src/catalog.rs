//! Projection of released capabilities into the builder catalog.
//!
//! VAPI owns no component inventory. Two existing registries feed it:
//! VGate's current signed Wasm releases, and the native-service descriptors
//! Valled is configured to deploy, selected by the packs this process
//! assembles (`crate::packs`). Both carry the same `ComponentCatalog`
//! metadata, which is enough to draw, validate, and lower a composition.

use std::collections::BTreeMap;

use valang::{CompileOptions, LanguageProfile};
use valle_core::components::{
    ComponentCatalog, ComponentCatalogKind, ComponentPort, ConfigurationApplyMode,
    ConfigurationField, ConfigurationKind,
};
use valle_core::releases::ComponentRelease;
use valle_core::services::NativeServiceDescriptor;

use crate::proto::{
    CatalogEntry, Port as ProtoPort, SettingApplyMode, SettingField as ProtoSettingField,
    SettingKind, SymbolKind,
};

pub type Port = ComponentPort;
pub type SettingField = ConfigurationField;

/// Everything a composition may install, keyed by component or service id.
pub type ComponentMap = BTreeMap<String, CatalogRelease>;

/// One installable capability: a signed Wasm release from VGate, or a
/// resident native service from the configured descriptor set.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CatalogRelease {
    Component(ComponentRelease),
    NativeService {
        descriptor: NativeServiceDescriptor,
        /// Packs that registered this service, as `pack:<id>` tags.
        packs: Vec<String>,
    },
}

impl CatalogRelease {
    pub fn catalog(&self) -> &ComponentCatalog {
        match self {
            Self::Component(release) => &release.descriptor.catalog,
            Self::NativeService { descriptor, .. } => &descriptor.catalog,
        }
    }

    pub fn id(&self) -> &str {
        match self {
            Self::Component(release) => &release.component_id,
            Self::NativeService { descriptor, .. } => descriptor.service_id.as_str(),
        }
    }

    pub fn version(&self) -> &str {
        match self {
            Self::Component(release) => &release.version,
            Self::NativeService { descriptor, .. } => descriptor.version.as_str(),
        }
    }

    pub fn native(&self) -> Option<&NativeServiceDescriptor> {
        match self {
            Self::Component(_) => None,
            Self::NativeService { descriptor, .. } => Some(descriptor),
        }
    }
}

pub fn components(releases: BTreeMap<String, ComponentRelease>) -> ComponentMap {
    releases
        .into_iter()
        .map(|(id, release)| (id, CatalogRelease::Component(release)))
        .collect()
}

pub fn entries(components: &ComponentMap) -> Vec<CatalogEntry> {
    let mut entries: Vec<_> = components.values().map(to_proto).collect();
    entries.sort_by(|left, right| {
        left.label
            .cmp(&right.label)
            .then(left.r#ref.cmp(&right.r#ref))
    });
    entries
}

pub fn find<'a>(reference: &str, components: &'a ComponentMap) -> Option<&'a CatalogRelease> {
    components
        .values()
        .find(|release| release.catalog().reference == reference)
}

pub fn component_reference(release: &CatalogRelease) -> String {
    format!("{}@{}", release.id(), release.version())
}

pub fn digest_with_components(components: &ComponentMap) -> String {
    let mut hasher = blake3::Hasher::new();
    for release in components.values() {
        // BTreeMap/BTreeSet fields make this deterministic. Hash the complete
        // release so presentation, ports, configuration, version, and object
        // identity all invalidate a stale palette. A Wasm release hashes
        // exactly as it did before native services joined the catalog.
        let bytes = match release {
            CatalogRelease::Component(release) => serde_json::to_vec(release),
            CatalogRelease::NativeService { descriptor, packs } => {
                serde_json::to_vec(&(descriptor, packs))
            }
        }
        .expect("catalog releases always serialize");
        hasher.update(&bytes);
    }
    hasher.finalize().to_hex().to_string()
}

pub fn compile_options() -> CompileOptions {
    CompileOptions::system(LanguageProfile::Valle)
}

fn to_proto(release: &CatalogRelease) -> CatalogEntry {
    let metadata = release.catalog();
    let mut tags: Vec<String> = metadata.tags.iter().cloned().collect();
    if let CatalogRelease::NativeService { packs, .. } = release {
        tags.extend(packs.iter().cloned());
    }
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
        version: release.version().to_owned(),
        tags,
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

pub fn declared_symbol_kind(release: &CatalogRelease) -> SymbolKind {
    symbol_kind(release.catalog().kind)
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

/// Converts a signed JSON default into its protobuf form without dropping
/// structure: objects become `Struct`s and arrays keep every item type.
/// `ComponentCatalog::validate` has already rejected defaults whose shape
/// does not match their field kind.
pub fn json_to_prost_value(value: &serde_json::Value) -> prost_types::Value {
    use prost_types::value::Kind;

    let kind = match value {
        serde_json::Value::Null => Kind::NullValue(0),
        serde_json::Value::Bool(flag) => Kind::BoolValue(*flag),
        serde_json::Value::Number(number) => Kind::NumberValue(number.as_f64().unwrap_or(0.0)),
        serde_json::Value::String(text) => Kind::StringValue(text.clone()),
        serde_json::Value::Array(items) => Kind::ListValue(prost_types::ListValue {
            values: items.iter().map(json_to_prost_value).collect(),
        }),
        serde_json::Value::Object(fields) => Kind::StructValue(prost_types::Struct {
            fields: fields
                .iter()
                .map(|(key, value)| (key.clone(), json_to_prost_value(value)))
                .collect(),
        }),
    };
    prost_types::Value { kind: Some(kind) }
}

/// The inverse of [`json_to_prost_value`]. Integral numbers within the exact
/// `f64` range come back as JSON integers, so an integer setting stays one.
pub fn prost_to_json(value: &prost_types::Value) -> serde_json::Value {
    use prost_types::value::Kind;

    match &value.kind {
        None | Some(Kind::NullValue(_)) => serde_json::Value::Null,
        Some(Kind::BoolValue(flag)) => serde_json::Value::Bool(*flag),
        Some(Kind::StringValue(text)) => serde_json::Value::String(text.clone()),
        Some(Kind::NumberValue(number))
            if number.fract() == 0.0 && number.abs() <= 9_007_199_254_740_991.0 =>
        {
            serde_json::json!(*number as i64)
        }
        Some(Kind::NumberValue(number)) => serde_json::json!(number),
        Some(Kind::ListValue(list)) => list.values.iter().map(prost_to_json).collect(),
        Some(Kind::StructValue(object)) => serde_json::Value::Object(struct_to_json(object)),
    }
}

pub fn struct_to_json(object: &prost_types::Struct) -> serde_json::Map<String, serde_json::Value> {
    object
        .fields
        .iter()
        .map(|(key, value)| (key.clone(), prost_to_json(value)))
        .collect()
}

pub fn json_to_struct(object: &serde_json::Map<String, serde_json::Value>) -> prost_types::Struct {
    prost_types::Struct {
        fields: object
            .iter()
            .map(|(key, value)| (key.clone(), json_to_prost_value(value)))
            .collect(),
    }
}

fn setting_kind(kind: ConfigurationKind) -> SettingKind {
    match kind {
        ConfigurationKind::Text => SettingKind::Text,
        ConfigurationKind::Number => SettingKind::Number,
        ConfigurationKind::Toggle => SettingKind::Toggle,
        ConfigurationKind::Choice => SettingKind::Choice,
        ConfigurationKind::TextList => SettingKind::TextList,
        ConfigurationKind::Object => SettingKind::Object,
        ConfigurationKind::List => SettingKind::List,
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
            id: "vact.rf-analyze",
            reference: "catalog/rf-analyze",
            label: "Rf Analyze",
            description: "Analyzes bounded IQ evidence with verified capture provenance.",
            kind: ComponentCatalogKind::Extractor,
            mode: ComponentExecutionMode::Job,
            role: "transform",
            pool: "rf",
            inputs: vec![
                port("capture", "Capture", "rf.capture.v1", true),
                port("iq", "Iq", "rf.iq.v1", true),
            ],
            outputs: vec![port("result", "Result", "rf.analysis.v1", true)],
            configuration: vec![
                setting_with_default(
                    "fft_size",
                    "Fft Size",
                    ConfigurationKind::Number,
                    "Power of two from 16 through 65536.",
                    serde_json::json!(2048),
                ),
                setting_with_default(
                    "minimum_snr_db",
                    "Minimum Snr Db",
                    ConfigurationKind::Number,
                    "Threshold relative to median bin power.",
                    serde_json::json!(12),
                ),
            ],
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
            (spec.id.into(), CatalogRelease::Component(release))
        })
        .chain(std::iter::once((
            "sact.receiver".to_owned(),
            CatalogRelease::NativeService {
                descriptor: test_native_receiver(),
                packs: vec!["pack:sensing-array".into()],
            },
        )))
        .collect()
}

/// A resident RF-shaped service registered by a pack: one object setting
/// whose shape only the pinned schema describes.
#[cfg(test)]
pub fn test_native_receiver() -> NativeServiceDescriptor {
    use std::collections::BTreeSet;

    use valle_core::{
        components::{ComponentCatalog, ComponentExecutionMode, ContractId},
        objects::{ContentDigest, ObjectRef},
        services::{
            OciImageReference, SERVICE_CONFIGURATION_SCHEMA_MEDIA_TYPE, ServiceHttpEndpoint,
            ServiceStartup,
        },
    };

    let schema = test_receiver_schema();
    let contract = |value: &str| ContractId::declared(value).unwrap();
    let accepts = BTreeSet::from([contract("rf.capture-request.v1")]);
    let emits = BTreeSet::from([contract("rf.capture.v1"), contract("rf.iq.v1")]);
    let mut catalog = ComponentCatalog::minimal(
        "catalog/receiver",
        "Receiver",
        "Bounded receive-only acquisition.",
        ComponentCatalogKind::Service,
        ComponentExecutionMode::Resident,
        "acquisition",
        "sact",
        &accepts,
        &emits,
    );
    catalog.configuration = vec![ConfigurationField {
        name: "bindings".into(),
        label: "Receiver bindings".into(),
        description: "Receivers this service may open, keyed by binding id.".into(),
        kind: ConfigurationKind::Object,
        required: true,
        default_value: None,
        choices: vec![],
        sensitive: false,
        apply_mode: ConfigurationApplyMode::Startup,
    }];
    NativeServiceDescriptor {
        runtime_service_id: None,
        service_id: valle_core::components::ComponentId::declared("sact.receiver").unwrap(),
        version: valle_core::components::ComponentVersion::declared("0.1.0").unwrap(),
        image: OciImageReference::pinned(
            "localhost:5000/receiver",
            ContentDigest::sha256("c".repeat(64)).unwrap(),
        )
        .unwrap(),
        startup: ServiceStartup {
            executable: "receiver".into(),
            arguments: vec!["serve".into()],
        },
        http: ServiceHttpEndpoint {
            port: 8087,
            liveness_path: "/health/live".into(),
            readiness_path: "/health/ready".into(),
        },
        configuration_schema: ObjectRef::immutable(
            "primary",
            "valle-components",
            "schemas/receiver/0.1.0.json",
            ContentDigest::blake3(blake3::hash(&schema).to_hex().to_string()).unwrap(),
            schema.len() as u64,
            SERVICE_CONFIGURATION_SCHEMA_MEDIA_TYPE,
        )
        .unwrap(),
        required_resources: BTreeSet::new(),
        accepts,
        emits,
        catalog,
    }
}

/// The pinned bytes behind `test_native_receiver`'s schema reference.
#[cfg(test)]
pub fn test_receiver_schema() -> Vec<u8> {
    serde_json::to_vec(&serde_json::json!({
        "$schema": valle_core::config_schema::DRAFT_2020_12,
        "type": "object",
        "required": ["schema_version", "deployment_id", "service_id", "runtime", "progress", "bindings"],
        "additionalProperties": false,
        "properties": {
            "schema_version": {"const": 1},
            "deployment_id": {"type": "string"},
            "service_id": {"type": "string"},
            "runtime": {"type": "object"},
            "progress": {"type": "object"},
            "bindings": {
                "type": "object",
                "minProperties": 1,
                "additionalProperties": {
                    "type": "object",
                    "required": ["backend", "sample_rates_hz", "gains_db"],
                    "properties": {
                        "backend": {"enum": ["fixture", "hackrf", "rtlsdr"]},
                        "sample_rates_hz": {"type": "array", "minItems": 1, "items": {"type": "number", "minimum": 1000}},
                        "gains_db": {"type": "object", "additionalProperties": {"type": "number", "minimum": 0, "maximum": 80}}
                    }
                }
            }
        }
    }))
    .unwrap()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_entries_are_projected_from_release_metadata() {
        let mut components = test_component_map();
        let Some(CatalogRelease::Component(release)) =
            components.get_mut("virgil:sec-edgar-target")
        else {
            unreachable!("fixture is a component release");
        };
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
        let Some(CatalogRelease::Component(release)) = changed.get_mut("virgil:sec-edgar-target")
        else {
            unreachable!("fixture is a component release");
        };
        release.descriptor.catalog.description = "Changed".into();
        assert_ne!(before, digest_with_components(&changed));
    }
}
