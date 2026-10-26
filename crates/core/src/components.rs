use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use crate::{
    jobs::InvocationLimits,
    objects::{ObjectRef, validate_token},
};

macro_rules! validated_id {
    ($name:ident, $label:literal) => {
        #[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
        #[serde(try_from = "String")]
        pub struct $name(String);

        impl $name {
            pub fn declared(value: impl Into<String>) -> anyhow::Result<Self> {
                let value = value.into();
                validate_token($label, &value)?;
                Ok(Self(value))
            }

            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl TryFrom<String> for $name {
            type Error = String;
            fn try_from(value: String) -> Result<Self, Self::Error> {
                Self::declared(value).map_err(|error| error.to_string())
            }
        }
    };
}

validated_id!(ComponentId, "component id");
validated_id!(ComponentVersion, "component version");
validated_id!(ContractId, "contract id");

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ComponentType {
    Worker,
    Service,
    Fact,
    Authority,
    Projection,
}

impl ComponentType {
    pub fn folder(self) -> &'static str {
        match self {
            Self::Worker => "workers",
            Self::Service => "services",
            Self::Fact => "facts",
            Self::Authority => "authorities",
            Self::Projection => "projections",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String")]
pub struct AbiVersion(String);

impl AbiVersion {
    pub fn declared(value: impl Into<String>) -> anyhow::Result<Self> {
        let value = value.into();
        anyhow::ensure!(!value.trim().is_empty(), "ABI version is empty");
        anyhow::ensure!(
            value.bytes().all(|byte| byte.is_ascii_alphanumeric()
                || matches!(byte, b'.' | b'_' | b'-' | b':' | b'@' | b'/')),
            "ABI version contains an unsupported character"
        );
        Ok(Self(value))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for AbiVersion {
    type Error = String;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::declared(value).map_err(|error| error.to_string())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HostCapability {
    ReadInputObject,
    WriteOutputObject,
    WriteIntermediateObject,
    /// Read-only access through the worker's long-lived ClickHouse client.
    ReadClickhouse,
    /// Read-only access through the worker's long-lived PostgreSQL pool.
    ReadPostgres,
    HttpApprovedSource,
    EmitProgress,
    StructuredLog,
    MonotonicClock,
}

/// How a component appears in the visual system builder.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ComponentCatalogKind {
    Target,
    Extractor,
    Fact,
    Indexer,
    Service,
}

impl ComponentCatalogKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Target => "target",
            Self::Extractor => "extractor",
            Self::Fact => "fact",
            Self::Indexer => "indexer",
            Self::Service => "service",
        }
    }
}

/// Whether Valle invokes the release for each unit of work or keeps it alive.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ComponentExecutionMode {
    Job,
    Resident,
}

impl ComponentExecutionMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Job => "job",
            Self::Resident => "resident",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConfigurationKind {
    Text,
    Number,
    Toggle,
    Choice,
    TextList,
    /// A JSON object whose shape the release's schema, not the catalog,
    /// describes (e.g. a service's keyed `bindings`).
    Object,
    /// A JSON array of any configuration values, including numbers and
    /// objects.
    List,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConfigurationApplyMode {
    Invocation,
    Startup,
    Deployment,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ComponentPort {
    pub name: String,
    pub label: String,
    pub description: String,
    pub contract: ContractId,
    pub required: bool,
    pub multiple: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConfigurationField {
    pub name: String,
    pub label: String,
    pub description: String,
    pub kind: ConfigurationKind,
    pub required: bool,
    pub default_value: Option<serde_json::Value>,
    pub choices: Vec<String>,
    pub sensitive: bool,
    pub apply_mode: ConfigurationApplyMode,
}

/// Immutable presentation and placement metadata signed as part of a release.
/// Values supplied by a user are deliberately not stored here; only their
/// schema is. User values belong to the world/deployment that uses the release.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ComponentCatalog {
    /// Stable opaque handle saved by Vux compositions.
    pub reference: String,
    pub display_name: String,
    pub description: String,
    pub kind: ComponentCatalogKind,
    pub execution_mode: ComponentExecutionMode,
    pub role: String,
    pub default_pool: String,
    pub inputs: Vec<ComponentPort>,
    pub outputs: Vec<ComponentPort>,
    pub configuration: Vec<ConfigurationField>,
    pub tags: BTreeSet<String>,
}

pub const WIT_CONTRACT_MEDIA_TYPE: &str = "application/wit";

// Keep your existing ID types and HostCapability definitions.

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ComponentDescriptor {
    pub component_id: ComponentId,
    pub version: ComponentVersion,
    pub abi: AbiVersion,

    /// Exact content-addressed WIT package used to build the component.
    pub wit_contract: ObjectRef,

    /// Exact content-addressed WebAssembly component.
    pub artifact: ObjectRef,

    pub accepts: BTreeSet<ContractId>,
    pub emits: BTreeSet<ContractId>,
    pub required_capabilities: BTreeSet<HostCapability>,
    pub default_limits: Option<InvocationLimits>,

    /// Builder-facing metadata bound to the same signature as the artifact,
    /// contracts, capabilities, and default execution limits.
    pub catalog: ComponentCatalog,
}

impl ComponentDescriptor {
    pub fn validate(&self) -> anyhow::Result<()> {
        anyhow::ensure!(
            self.wit_contract.media_type() == WIT_CONTRACT_MEDIA_TYPE,
            "component WIT contract must use {WIT_CONTRACT_MEDIA_TYPE}"
        );

        anyhow::ensure!(
            self.wit_contract.size_bytes() > 0,
            "component WIT contract is empty"
        );

        anyhow::ensure!(
            matches!(
                self.artifact.media_type(),
                "application/wasm" | "application/wasm+component"
            ),
            "component artifact must use a WASM media type"
        );

        anyhow::ensure!(
            self.artifact.size_bytes() > 0,
            "component artifact is empty"
        );

        anyhow::ensure!(
            !self.accepts.is_empty() || self.catalog.kind == ComponentCatalogKind::Target,
            "only target components may accept no contracts"
        );

        self.catalog.validate(&self.accepts, &self.emits)?;

        if let Some(limits) = &self.default_limits {
            limits.validate()?;
        }

        Ok(())
    }
}

impl ComponentCatalog {
    /// Builds a valid, intentionally plain catalog entry from contracts.
    /// Publishers should normally supply richer labels and configuration,
    /// but this keeps internal fixtures and simple components concise.
    #[allow(clippy::too_many_arguments)]
    pub fn minimal(
        reference: impl Into<String>,
        display_name: impl Into<String>,
        description: impl Into<String>,
        kind: ComponentCatalogKind,
        execution_mode: ComponentExecutionMode,
        role: impl Into<String>,
        default_pool: impl Into<String>,
        accepts: &BTreeSet<ContractId>,
        emits: &BTreeSet<ContractId>,
    ) -> Self {
        let port = |contract: &ContractId, required| ComponentPort {
            name: contract.as_str().to_owned(),
            label: contract.as_str().to_owned(),
            description: String::new(),
            contract: contract.clone(),
            required,
            multiple: false,
        };
        Self {
            reference: reference.into(),
            display_name: display_name.into(),
            description: description.into(),
            kind,
            execution_mode,
            role: role.into(),
            default_pool: default_pool.into(),
            inputs: accepts
                .iter()
                .map(|contract| port(contract, true))
                .collect(),
            outputs: emits.iter().map(|contract| port(contract, false)).collect(),
            configuration: Vec::new(),
            tags: BTreeSet::new(),
        }
    }

    pub(crate) fn validate(
        &self,
        accepts: &BTreeSet<ContractId>,
        emits: &BTreeSet<ContractId>,
    ) -> anyhow::Result<()> {
        validate_catalog_reference(&self.reference)?;
        validate_text("component display name", &self.display_name, 120, false)?;
        validate_text("component description", &self.description, 2_000, false)?;
        validate_token("component role", &self.role)?;
        validate_token("component default pool", &self.default_pool)?;

        let input_contracts = validate_ports("input", &self.inputs)?;
        let output_contracts = validate_ports("output", &self.outputs)?;
        anyhow::ensure!(
            &input_contracts == accepts,
            "catalog input contracts do not match descriptor accepts"
        );
        anyhow::ensure!(
            &output_contracts == emits,
            "catalog output contracts do not match descriptor emits"
        );

        let mut setting_names = BTreeSet::new();
        for field in &self.configuration {
            validate_token("configuration field name", &field.name)?;
            anyhow::ensure!(
                setting_names.insert(field.name.as_str()),
                "duplicate configuration field `{}`",
                field.name
            );
            validate_text("configuration field label", &field.label, 120, false)?;
            validate_text(
                "configuration field description",
                &field.description,
                1_000,
                true,
            )?;
            anyhow::ensure!(
                field.kind == ConfigurationKind::Choice || field.choices.is_empty(),
                "only choice configuration fields may declare choices"
            );
            if field.kind == ConfigurationKind::Choice {
                anyhow::ensure!(
                    !field.choices.is_empty(),
                    "choice configuration field `{}` declares no choices",
                    field.name
                );
                let mut choices = BTreeSet::new();
                for choice in &field.choices {
                    validate_text("configuration choice", choice, 240, false)?;
                    anyhow::ensure!(choices.insert(choice), "duplicate configuration choice");
                }
            }
            anyhow::ensure!(
                !field.sensitive || field.default_value.is_none(),
                "sensitive configuration field `{}` cannot have a default value",
                field.name
            );
            if let Some(default) = &field.default_value {
                validate_configuration_value(field, default)?;
            }
        }

        for tag in &self.tags {
            validate_token("component tag", tag)?;
        }
        Ok(())
    }
}

fn validate_catalog_reference(value: &str) -> anyhow::Result<()> {
    anyhow::ensure!(
        value.starts_with("catalog/"),
        "catalog reference must start with `catalog/`"
    );
    anyhow::ensure!(
        value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric()
                || matches!(byte, b'.' | b'_' | b'-' | b'/' | b':')),
        "catalog reference contains an unsupported character"
    );
    anyhow::ensure!(
        !value.split('/').any(|part| matches!(part, "" | "." | "..")),
        "catalog reference contains an unsafe path segment"
    );
    Ok(())
}

fn validate_text(
    label: &str,
    value: &str,
    max_chars: usize,
    allow_empty: bool,
) -> anyhow::Result<()> {
    if !allow_empty {
        anyhow::ensure!(!value.trim().is_empty(), "{label} is empty");
    }
    anyhow::ensure!(value.chars().count() <= max_chars, "{label} is too long");
    Ok(())
}

fn validate_ports(label: &str, ports: &[ComponentPort]) -> anyhow::Result<BTreeSet<ContractId>> {
    let mut names = BTreeSet::new();
    let mut contracts = BTreeSet::new();
    for port in ports {
        validate_token("component port name", &port.name)?;
        anyhow::ensure!(
            names.insert(port.name.as_str()),
            "duplicate {label} port `{}`",
            port.name
        );
        validate_text("component port label", &port.label, 120, false)?;
        validate_text("component port description", &port.description, 1_000, true)?;
        contracts.insert(port.contract.clone());
    }
    Ok(contracts)
}

fn validate_configuration_value(
    field: &ConfigurationField,
    value: &serde_json::Value,
) -> anyhow::Result<()> {
    let valid = match (&field.kind, value) {
        (ConfigurationKind::Text, serde_json::Value::String(_)) => true,
        (ConfigurationKind::Number, serde_json::Value::Number(_)) => true,
        (ConfigurationKind::Toggle, serde_json::Value::Bool(_)) => true,
        (ConfigurationKind::Choice, serde_json::Value::String(choice)) => {
            field.choices.contains(choice)
        }
        (ConfigurationKind::TextList, serde_json::Value::Array(values)) => {
            values.iter().all(serde_json::Value::is_string)
        }
        (ConfigurationKind::Object, serde_json::Value::Object(_)) => true,
        (ConfigurationKind::List, serde_json::Value::Array(_)) => true,
        _ => false,
    };
    anyhow::ensure!(
        valid,
        "configuration field `{}` has an invalid default value",
        field.name
    );
    Ok(())
}
