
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

use crate::adapters::{DataClients, wasm::proto::HostInput};


pub async fn prepare_inputs(
    inputs: &[ComponentInput],
) -> Result<(Vec<HostInput>, Vec<abi_guest::Input>), ComponentFailure> {
    let mut host_inputs = Vec::with_capacity(inputs.len());
    let mut invocation_inputs = Vec::with_capacity(inputs.len());
    for (index, input) in inputs.iter().enumerate() {
        let bytes = tokio::fs::read(input.artifact.path())
            .await
            .map_err(|error| failure("input_read_failed", error.to_string()))?;
        let actual_size = u64::try_from(bytes.len())
            .map_err(|_| failure("input_too_large", "input exceeds the host address space"))?;
        if actual_size != input.artifact.size_bytes() {
            return Err(failure(
                "verified_input_changed",
                format!(
                    "verified input size changed from {} to {actual_size} bytes",
                    input.artifact.size_bytes()
                ),
            ));
        }
        let handle = u32::try_from(index + 1)
            .map_err(|_| failure("too_many_inputs", "input handle space exhausted"))?;
        invocation_inputs.push(abi_guest::Input {
            handle: abi_host::InputHandle { value: handle },
            contract: input.contract.as_str().to_owned(),
            size_bytes: actual_size,
        });
        host_inputs.push(HostInput { bytes });
    }
    Ok((host_inputs, invocation_inputs))
}

pub fn ensure_data_clients(
    data: &DataClients,
    descriptor: &ComponentDescriptor,
) -> Result<(), ComponentFailure> {
    if descriptor
        .required_capabilities
        .contains(&HostCapability::ReadClickhouse)
    {
        data.clickhouse(&descriptor.required_capabilities)
            .map_err(|error| failure("clickhouse_unavailable", error.to_string()))?;
    }
    if descriptor
        .required_capabilities
        .contains(&HostCapability::ReadPostgres)
    {
        let postgres: &Arc<crate::adapters::PostgresReadClient> = data
            .postgres(&descriptor.required_capabilities)
            .map_err(|error| failure("postgres_unavailable", error.to_string()))?;
        let _ = postgres.pool();
    }
    Ok(())
}

pub fn effective_timeout(
    limits: &InvocationLimits,
    execution: &ExecutionContext,
) -> Result<Duration, ComponentFailure> {
    let configured = Duration::from_millis(limits.timeout_ms);
    let Some(deadline) = execution.deadline_unix_ms else {
        return Ok(configured);
    };
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|error| failure("host_clock_failed", error.to_string()))?;
    let now_ms = u64::try_from(now.as_millis())
        .map_err(|_| failure("host_clock_failed", "system clock value overflow"))?;
    let remaining_ms = deadline.checked_sub(now_ms).ok_or_else(|| {
        failure(
            "invocation_deadline_exceeded",
            "job deadline passed before component execution",
        )
    })?;
    if remaining_ms == 0 {
        return Err(failure(
            "invocation_deadline_exceeded",
            "job deadline passed before component execution",
        ));
    }
    Ok(configured.min(Duration::from_millis(remaining_ms)))
}

pub fn runtime_failure(error: wasmtime::Error) -> ComponentFailure {
    match error.downcast_ref::<wasmtime::Trap>() {
        Some(wasmtime::Trap::OutOfFuel) => failure(
            "fuel_exhausted",
            "component exhausted its invocation fuel allowance",
        ),
        Some(wasmtime::Trap::Interrupt) => failure(
            "invocation_interrupted",
            "component invocation was interrupted",
        ),
        _ => failure("component_trap", error.to_string()),
    }
}

pub fn host_error(code: abi_host::ErrorCode, message: impl Into<String>) -> abi_host::HostError {
    abi_host::HostError {
        code,
        message: message.into(),
    }
}

pub fn failure(code: impl Into<String>, message: impl Into<String>) -> ComponentFailure {
    ComponentFailure {
        code: code.into(),
        message: message.into(),
        retryable: false,
    }
}