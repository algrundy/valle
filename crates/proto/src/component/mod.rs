use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use crate::object::ObjectRef;

#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String")]
pub struct ComponentId(String);

impl ComponentId {
    pub fn declared(value: impl Into<String>) -> anyhow::Result<Self> {
        let value = value.into();
        anyhow::ensure!(!value.trim().is_empty(), "component id is empty");
        anyhow::ensure!(
            value
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-')),
            "component id contains an unsupported character"
        );
        Ok(Self(value))
    }
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for ComponentId {
    type Error = String;
    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::declared(value).map_err(|error| error.to_string())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String")]
pub struct ComponentVersion(String);

impl ComponentVersion {
    pub fn declared(value: impl Into<String>) -> anyhow::Result<Self> {
        let value = value.into();
        anyhow::ensure!(!value.trim().is_empty(), "component version is empty");
        anyhow::ensure!(
            value
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric()
                    || matches!(byte, b'.' | b'_' | b'-' | b'+')),
            "component version contains an unsupported character"
        );
        Ok(Self(value))
    }
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for ComponentVersion {
    type Error = String;
    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::declared(value).map_err(|error| error.to_string())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String")]
pub struct AbiVersion(String);

impl AbiVersion {
    pub fn declared(value: impl Into<String>) -> anyhow::Result<Self> {
        let value = value.into();
        anyhow::ensure!(!value.trim().is_empty(), "ABI version is empty");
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

#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String")]
pub struct ContractId(String);

impl ContractId {
    pub fn declared(value: impl Into<String>) -> anyhow::Result<Self> {
        let value = value.into();
        anyhow::ensure!(!value.trim().is_empty(), "contract id is empty");
        Ok(Self(value))
    }
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for ContractId {
    type Error = String;
    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::declared(value).map_err(|error| error.to_string())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ComponentContract {
    AcquireDocument,
    DecodeDocument,
    SegmentDocument,
    AnalyzeDocument,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HostCapability {
    ReadInputObject,
    WriteDocumentObject,
    WriteIntermediateObject,
    WriteCandidatePartition,
    HttpApprovedSource,
    EmitDocumentReady,
    EmitCandidateReady,
    StructuredLog,
    MonotonicClock,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "ComponentDescriptorWire")]
pub struct ComponentDescriptor {
    pub component_id: ComponentId,
    pub version: ComponentVersion,
    pub implements: ComponentContract,
    pub artifact: ObjectRef,
    pub abi_version: AbiVersion,
    pub required_capabilities: BTreeSet<HostCapability>,
    pub emits: BTreeSet<ContractId>,
}

#[derive(Deserialize)]
struct ComponentDescriptorWire {
    component_id: ComponentId,
    version: ComponentVersion,
    implements: ComponentContract,
    artifact: ObjectRef,
    abi_version: AbiVersion,
    required_capabilities: BTreeSet<HostCapability>,
    emits: BTreeSet<ContractId>,
}

impl TryFrom<ComponentDescriptorWire> for ComponentDescriptor {
    type Error = String;
    fn try_from(value: ComponentDescriptorWire) -> Result<Self, Self::Error> {
        Self::validated(
            value.component_id,
            value.version,
            value.implements,
            value.artifact,
            value.abi_version,
            value.required_capabilities,
            value.emits,
        )
        .map_err(|error| error.to_string())
    }
}

impl ComponentDescriptor {
    pub fn validated(
        component_id: ComponentId,
        version: ComponentVersion,
        implements: ComponentContract,
        artifact: ObjectRef,
        abi_version: AbiVersion,
        required_capabilities: BTreeSet<HostCapability>,
        emits: BTreeSet<ContractId>,
    ) -> anyhow::Result<Self> {
        anyhow::ensure!(
            matches!(
                artifact.media_type(),
                "application/wasm" | "application/wasm+component"
            ),
            "component artifact must use a WASM media type"
        );
        anyhow::ensure!(
            !emits.is_empty(),
            "component must emit at least one contract"
        );
        validate_capabilities(implements, &required_capabilities)?;
        Ok(Self {
            component_id,
            version,
            implements,
            artifact,
            abi_version,
            required_capabilities,
            emits,
        })
    }
}

fn validate_capabilities(
    contract: ComponentContract,
    capabilities: &BTreeSet<HostCapability>,
) -> anyhow::Result<()> {
    let allows_network = contract == ComponentContract::AcquireDocument;
    anyhow::ensure!(
        allows_network || !capabilities.contains(&HostCapability::HttpApprovedSource),
        "only acquisition components may request network access"
    );
    anyhow::ensure!(
        contract != ComponentContract::AcquireDocument
            || !capabilities.contains(&HostCapability::WriteCandidatePartition),
        "acquisition components cannot write candidate partitions"
    );
    Ok(())
}
