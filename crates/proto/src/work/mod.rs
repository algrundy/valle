use serde::{Deserialize, Serialize};

use crate::{
    component::ContractId,
    object::{ObjectRef, SignedObjectRef},
    tenant::context::ExecutionContext,
};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TypedObjectRef {
    pub contract: ContractId,
    pub object: ObjectRef,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String")]
pub struct MessageId(String);
impl MessageId {
    pub fn issued(value: impl Into<String>) -> anyhow::Result<Self> {
        let value = value.into();
        validate_id("message id", &value)?;
        Ok(Self(value))
    }
    pub fn as_str(&self) -> &str {
        &self.0
    }
}
impl TryFrom<String> for MessageId {
    type Error = String;
    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::issued(value).map_err(|error| error.to_string())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String")]
pub struct IdempotencyKey(String);
impl IdempotencyKey {
    pub fn issued(value: impl Into<String>) -> anyhow::Result<Self> {
        let value = value.into();
        validate_id("idempotency key", &value)?;
        Ok(Self(value))
    }
    pub fn as_str(&self) -> &str {
        &self.0
    }
}
impl TryFrom<String> for IdempotencyKey {
    type Error = String;
    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::issued(value).map_err(|error| error.to_string())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StepKind {
    Acquire,
    Extract,
    ComposeFacts,
    EnrichAnalytics,
    IndexSearch,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "WorkEnvelopeWire")]
pub struct WorkEnvelope {
    pub schema_version: u32,
    pub message_id: MessageId,
    pub idempotency_key: IdempotencyKey,
    pub execution: ExecutionContext,
    pub step: StepKind,
    pub step_id: String,
    pub manifest: SignedObjectRef,
    pub component_descriptor: SignedObjectRef,
    pub inputs: Vec<TypedObjectRef>,
    pub attempt: u32,
    pub deadline_unix_ms: Option<u64>,
}

#[derive(Deserialize)]
struct WorkEnvelopeWire {
    schema_version: u32,
    message_id: MessageId,
    idempotency_key: IdempotencyKey,
    execution: ExecutionContext,
    step: StepKind,
    step_id: String,
    manifest: SignedObjectRef,
    component_descriptor: SignedObjectRef,
    inputs: Vec<TypedObjectRef>,
    attempt: u32,
    deadline_unix_ms: Option<u64>,
}

impl WorkEnvelope {
    #[allow(clippy::too_many_arguments)]
    pub fn validated(
        schema_version: u32,
        message_id: MessageId,
        idempotency_key: IdempotencyKey,
        execution: ExecutionContext,
        step: StepKind,
        step_id: impl Into<String>,
        manifest: SignedObjectRef,
        component_descriptor: SignedObjectRef,
        inputs: Vec<TypedObjectRef>,
        attempt: u32,
        deadline_unix_ms: Option<u64>,
    ) -> anyhow::Result<Self> {
        let envelope = Self {
            schema_version,
            message_id,
            idempotency_key,
            execution,
            step,
            step_id: step_id.into(),
            manifest,
            component_descriptor,
            inputs,
            attempt,
            deadline_unix_ms,
        };
        anyhow::ensure!(
            envelope.schema_version > 0,
            "work envelope schema version must be positive"
        );
        validate_id("step id", &envelope.step_id)?;
        anyhow::ensure!(
            envelope.step == StepKind::Acquire || !envelope.inputs.is_empty(),
            "non-acquisition work envelope has no inputs"
        );
        Ok(envelope)
    }
}

impl TryFrom<WorkEnvelopeWire> for WorkEnvelope {
    type Error = String;
    fn try_from(value: WorkEnvelopeWire) -> Result<Self, Self::Error> {
        Self::validated(
            value.schema_version,
            value.message_id,
            value.idempotency_key,
            value.execution,
            value.step,
            value.step_id,
            value.manifest,
            value.component_descriptor,
            value.inputs,
            value.attempt,
            value.deadline_unix_ms,
        )
        .map_err(|error| error.to_string())
    }
}

fn validate_id(label: &str, value: &str) -> anyhow::Result<()> {
    anyhow::ensure!(!value.trim().is_empty(), "{label} is empty");
    anyhow::ensure!(
        value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-' | b':')),
        "{label} contains an unsupported character"
    );
    Ok(())
}
