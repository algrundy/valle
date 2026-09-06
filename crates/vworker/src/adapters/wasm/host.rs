
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use async_trait::async_trait;
use bytes::Bytes;
use vact_host_bindings::{
    exports::virgil::vact::guest as abi_guest, virgil::vact::host as abi_host,
};
use valle_core::{
    components::{ComponentDescriptor, ContractId, HostCapability},
    context::ExecutionContext,
    jobs::InvocationLimits,
    runtime::{
        CompiledVactComponent, ComponentFailure, ComponentInput, ComponentOutput, VactRuntime,
    },
};
use wasmtime::{
    Store, StoreLimits, StoreLimitsBuilder,
    component::{HasSelf, Linker},
};

use crate::adapters::wasm::{MAXIMUM_LOG_FIELD_KEY_BYTES, MAXIMUM_LOG_FIELD_VALUE_BYTES, MAXIMUM_LOG_FIELDS, MAXIMUM_LOG_MESSAGE_BYTES, MAXIMUM_PROGRESS_UNIT_BYTES, aux::{failure, host_error}, proto::{HostInput, PendingOutput}};


pub struct HostState {
    pub inputs: Vec<HostInput>,
    pub outputs: BTreeMap<u32, PendingOutput>,
    pub next_output_handle: u32,
    pub output_bytes: u64,
    pub maximum_output_bytes: u64,
    pub allowed_outputs: BTreeSet<ContractId>,
    pub capabilities: BTreeSet<HostCapability>,
    pub started: Instant,
    pub execution_id: String,
    pub trace_id: String,
    pub store_limits: StoreLimits,
}

impl HostState {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        inputs: Vec<HostInput>,
        allowed_outputs: BTreeSet<ContractId>,
        capabilities: BTreeSet<HostCapability>,
        maximum_output_bytes: u64,
        execution: &ExecutionContext,
        store_limits: StoreLimits,
    ) -> Self {
        Self {
            inputs,
            outputs: BTreeMap::new(),
            next_output_handle: 1,
            output_bytes: 0,
            maximum_output_bytes,
            allowed_outputs,
            capabilities,
            started: Instant::now(),
            execution_id: execution.execution_id.clone(),
            trace_id: execution.trace_id.clone(),
            store_limits,
        }
    }

    fn require(&self, capability: HostCapability) -> Result<(), abi_host::HostError> {
        if self.capabilities.contains(&capability) {
            Ok(())
        } else {
            Err(host_error(
                abi_host::ErrorCode::PermissionDenied,
                format!("component was not granted {capability:?}"),
            ))
        }
    }

    pub fn finish_outputs(self) -> Result<Vec<ComponentOutput>, ComponentFailure> {
        self.outputs
            .into_values()
            .map(|output| {
                let emitted_records = output.emitted_records.ok_or_else(|| {
                    failure(
                        "unfinished_output",
                        format!(
                            "component did not finish output {}",
                            output.contract.as_str()
                        ),
                    )
                })?;
                Ok(ComponentOutput {
                    contract: output.contract,
                    bytes: Bytes::from(output.bytes),
                    emitted_records,
                })
            })
            .collect()
    }
}

impl abi_host::Host for HostState {
    async fn read(
        &mut self,
        input: abi_host::InputHandle,
        offset: u64,
        maximum_bytes: u32,
    ) -> Result<Vec<u8>, abi_host::HostError> {
        self.require(HostCapability::ReadInputObject)?;
        if maximum_bytes == 0 {
            return Err(host_error(
                abi_host::ErrorCode::InvalidArgument,
                "read size must be positive",
            ));
        }
        let index = input.value.checked_sub(1).ok_or_else(|| {
            host_error(abi_host::ErrorCode::InvalidHandle, "invalid input handle")
        })?;
        let input = self.inputs.get(index as usize).ok_or_else(|| {
            host_error(abi_host::ErrorCode::InvalidHandle, "invalid input handle")
        })?;
        let offset = usize::try_from(offset).map_err(|_| {
            host_error(
                abi_host::ErrorCode::InvalidArgument,
                "input offset exceeds the host address space",
            )
        })?;
        if offset > input.bytes.len() {
            return Err(host_error(
                abi_host::ErrorCode::InvalidArgument,
                "input offset is beyond the end of the object",
            ));
        }

        let end = offset
            .saturating_add(maximum_bytes as usize)
            .min(input.bytes.len());
        Ok(input.bytes[offset..end].to_vec())
    }

    async fn create_output(
        &mut self,
        contract: String,
    ) -> Result<abi_host::OutputHandle, abi_host::HostError> {
        self.require(HostCapability::WriteOutputObject)?;
        let contract = ContractId::declared(contract)
            .map_err(|error| host_error(abi_host::ErrorCode::InvalidArgument, error.to_string()))?;
        if !self.allowed_outputs.contains(&contract) {
            return Err(host_error(
                abi_host::ErrorCode::PermissionDenied,
                format!("component is not authorized to emit {}", contract.as_str()),
            ));
        }
        let handle = self.next_output_handle;
        self.next_output_handle = self.next_output_handle.checked_add(1).ok_or_else(|| {
            host_error(
                abi_host::ErrorCode::LimitExceeded,
                "output handle space exhausted",
            )
        })?;
        self.outputs.insert(
            handle,
            PendingOutput {
                contract,
                bytes: Vec::new(),
                emitted_records: None,
            },
        );
        Ok(abi_host::OutputHandle { value: handle })
    }

    async fn write(
        &mut self,
        output: abi_host::OutputHandle,
        bytes: Vec<u8>,
    ) -> Result<(), abi_host::HostError> {
        self.require(HostCapability::WriteOutputObject)?;
        let pending = self.outputs.get_mut(&output.value).ok_or_else(|| {
            host_error(abi_host::ErrorCode::InvalidHandle, "invalid output handle")
        })?;
        if pending.emitted_records.is_some() {
            return Err(host_error(
                abi_host::ErrorCode::InvalidArgument,
                "cannot write a finished output",
            ));
        }
        let added = u64::try_from(bytes.len()).map_err(|_| {
            host_error(
                abi_host::ErrorCode::LimitExceeded,
                "output size exceeds the host address space",
            )
        })?;
        let new_total = self.output_bytes.checked_add(added).ok_or_else(|| {
            host_error(
                abi_host::ErrorCode::LimitExceeded,
                "output byte count overflow",
            )
        })?;
        if new_total > self.maximum_output_bytes {
            return Err(host_error(
                abi_host::ErrorCode::LimitExceeded,
                format!(
                    "component output exceeds the {}-byte invocation limit",
                    self.maximum_output_bytes
                ),
            ));
        }
        pending.bytes.extend_from_slice(&bytes);
        self.output_bytes = new_total;
        Ok(())
    }

    async fn finish(
        &mut self,
        output: abi_host::OutputHandle,
        emitted_records: u64,
    ) -> Result<(), abi_host::HostError> {
        self.require(HostCapability::WriteOutputObject)?;
        let pending = self.outputs.get_mut(&output.value).ok_or_else(|| {
            host_error(abi_host::ErrorCode::InvalidHandle, "invalid output handle")
        })?;
        if pending.emitted_records.is_some() {
            return Err(host_error(
                abi_host::ErrorCode::InvalidArgument,
                "output is already finished",
            ));
        }
        pending.emitted_records = Some(emitted_records);
        Ok(())
    }

    async fn emit_progress(
        &mut self,
        completed: u64,
        total: Option<u64>,
        unit: String,
    ) -> Result<(), abi_host::HostError> {
        self.require(HostCapability::EmitProgress)?;
        if unit.trim().is_empty() || unit.len() > MAXIMUM_PROGRESS_UNIT_BYTES {
            return Err(host_error(
                abi_host::ErrorCode::InvalidArgument,
                "progress unit is empty or too long",
            ));
        }
        if total.is_some_and(|total| completed > total) {
            return Err(host_error(
                abi_host::ErrorCode::InvalidArgument,
                "progress completed value exceeds total",
            ));
        }
        tracing::info!(
            execution_id = %self.execution_id,
            trace_id = %self.trace_id,
            completed,
            total,
            unit = %unit,
            "component progress"
        );
        Ok(())
    }

    async fn log(
        &mut self,
        level: abi_host::LogLevel,
        message: String,
        fields: Vec<abi_host::LogField>,
    ) -> Result<(), abi_host::HostError> {
        self.require(HostCapability::StructuredLog)?;
        if message.len() > MAXIMUM_LOG_MESSAGE_BYTES
            || fields.len() > MAXIMUM_LOG_FIELDS
            || fields.iter().any(|field| {
                field.key.is_empty()
                    || field.key.len() > MAXIMUM_LOG_FIELD_KEY_BYTES
                    || field.value.len() > MAXIMUM_LOG_FIELD_VALUE_BYTES
            })
        {
            return Err(host_error(
                abi_host::ErrorCode::InvalidArgument,
                "structured log message or fields exceed host limits",
            ));
        }
        match level {
            abi_host::LogLevel::Debug => tracing::debug!(
                execution_id = %self.execution_id,
                trace_id = %self.trace_id,
                fields = ?fields,
                "{message}"
            ),
            abi_host::LogLevel::Info => tracing::info!(
                execution_id = %self.execution_id,
                trace_id = %self.trace_id,
                fields = ?fields,
                "{message}"
            ),
            abi_host::LogLevel::Warn => tracing::warn!(
                execution_id = %self.execution_id,
                trace_id = %self.trace_id,
                fields = ?fields,
                "{message}"
            ),
            abi_host::LogLevel::Error => tracing::error!(
                execution_id = %self.execution_id,
                trace_id = %self.trace_id,
                fields = ?fields,
                "{message}"
            ),
        }
        Ok(())
    }

    async fn monotonic_milliseconds(&mut self) -> Result<u64, abi_host::HostError> {
        self.require(HostCapability::MonotonicClock)?;
        self.started.elapsed().as_millis().try_into().map_err(|_| {
            host_error(
                abi_host::ErrorCode::LimitExceeded,
                "monotonic clock value overflow",
            )
        })
    }
}
