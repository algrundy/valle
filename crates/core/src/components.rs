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
        pub struct $name(pub String);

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
    Fact,
    Authority,
    Projection,
}

impl ComponentType {
    pub fn folder(self) -> &'static str {
        match self {
            Self::Worker => "workers",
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
            !self.accepts.is_empty(),
            "component accepts no contracts"
        );

        anyhow::ensure!(
            !self.emits.is_empty(),
            "component emits no contracts"
        );

        if let Some(limits) = &self.default_limits {
            limits.validate()?;
        }

        Ok(())
    }
}

