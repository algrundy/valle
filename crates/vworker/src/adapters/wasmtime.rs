use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use async_trait::async_trait;
use bytes::Bytes;
use vact_host_bindings::{exports::valle::vact::guest as abi_guest, valle::vact::host as abi_host};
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

use super::DataClients;

const FUEL_YIELD_INTERVAL: u64 = 10_000;
const MAXIMUM_LOG_MESSAGE_BYTES: usize = 8 * 1024;
const MAXIMUM_LOG_FIELDS: usize = 64;
const MAXIMUM_LOG_FIELD_KEY_BYTES: usize = 128;
const MAXIMUM_LOG_FIELD_VALUE_BYTES: usize = 2 * 1024;
const MAXIMUM_PROGRESS_UNIT_BYTES: usize = 128;

pub struct WasmtimeVactEngine {
    engine: wasmtime::Engine,
    data: Arc<DataClients>,
}

impl WasmtimeVactEngine {
    pub fn new() -> anyhow::Result<Self> {
        let mut config = wasmtime::Config::new();
        config.wasm_component_model(true);
        config.consume_fuel(true);
        Ok(Self {
            engine: wasmtime::Engine::new(&config)?,
            data: Arc::new(DataClients::default()),
        })
    }

    pub fn with_data_clients(mut self, data: Arc<DataClients>) -> Self {
        self.data = data;
        self
    }

    pub fn engine(&self) -> &wasmtime::Engine {
        &self.engine
    }
}

#[async_trait]
impl VactRuntime for WasmtimeVactEngine {
    async fn compile(
        &self,
        descriptor: &ComponentDescriptor,
        component: &valle_core::artifacts::VerifiedArtifact,
        wit_contract: &valle_core::artifacts::VerifiedArtifact,
    ) -> anyhow::Result<Arc<CompiledVactComponent>> {
        anyhow::ensure!(
            descriptor.abi.as_str() == vact_host_bindings::ABI,
            "unsupported component ABI {}; expected {}",
            descriptor.abi.as_str(),
            vact_host_bindings::ABI
        );
        let wit = tokio::fs::read(wit_contract.path()).await?;
        anyhow::ensure!(
            wit.as_slice() == vact_host_bindings::WIT.as_bytes(),
            "published WIT contract does not match the supported {} host ABI",
            vact_host_bindings::ABI
        );
        let compiled = wasmtime::component::Component::from_file(&self.engine, component.path())?;
        Ok(Arc::new(compiled))
    }

    async fn execute(
        &self,
        component: Arc<CompiledVactComponent>,
        binding_id: &str,
        configuration: &BTreeMap<String, String>,
        inputs: &[ComponentInput],
        descriptor: &ComponentDescriptor,
        limits: &InvocationLimits,
        execution: &ExecutionContext,
    ) -> Result<Vec<ComponentOutput>, ComponentFailure> {
        let component = component
            .downcast_ref::<wasmtime::component::Component>()
            .ok_or_else(|| failure("invalid_compiled_component", "engine cache type mismatch"))?;

        ensure_data_clients(&self.data, descriptor)?;
        let memory_limit = usize::try_from(limits.maximum_memory_bytes).map_err(|_| {
            failure(
                "invalid_invocation_limit",
                "memory limit exceeds the host address space",
            )
        })?;
        let (host_inputs, invocation_inputs) = prepare_inputs(inputs).await?;
        // Evaluate the absolute deadline after input preparation so time spent
        // reading an input can never extend a caller-supplied deadline.
        let timeout = effective_timeout(limits, execution)?;
        let host = HostState::new(
            host_inputs,
            descriptor.emits.clone(),
            descriptor.required_capabilities.clone(),
            limits.maximum_output_bytes,
            execution,
            StoreLimitsBuilder::new()
                .memory_size(memory_limit)
                .trap_on_grow_failure(true)
                .build(),
        );

        let invocation = abi_guest::Invocation {
            binding_id: binding_id.to_owned(),
            inputs: invocation_inputs,
            configuration: configuration
                .iter()
                .map(|(key, value)| abi_guest::ConfigEntry {
                    key: key.clone(),
                    value: value.clone(),
                })
                .collect(),
        };
        let mut store = Store::new(&self.engine, host);
        store.limiter(|state| &mut state.store_limits);
        store
            .set_fuel(limits.maximum_fuel)
            .map_err(|error| failure("invalid_invocation_limit", error.to_string()))?;
        store
            .fuel_async_yield_interval(Some(limits.maximum_fuel.clamp(1, FUEL_YIELD_INTERVAL)))
            .map_err(|error| failure("invalid_invocation_limit", error.to_string()))?;

        let mut linker = Linker::new(&self.engine);
        vact_host_bindings::Component::add_to_linker::<_, HasSelf<_>>(&mut linker, |state| state)
            .map_err(|error| failure("vact_link_failed", error.to_string()))?;

        let invocation_result = tokio::time::timeout(timeout, async {
            let bindings =
                vact_host_bindings::Component::instantiate_async(&mut store, component, &linker)
                    .await
                    .map_err(|error| {
                        failure("component_instantiation_failed", error.to_string())
                    })?;
            bindings
                .valle_vact_guest()
                .call_process(&mut store, &invocation)
                .await
                .map_err(runtime_failure)?
                .map_err(|guest| ComponentFailure {
                    code: guest.code,
                    message: guest.message,
                    retryable: guest.retryable,
                })
        })
        .await
        .map_err(|_| {
            failure(
                "invocation_timeout",
                format!("component exceeded its {} ms deadline", timeout.as_millis()),
            )
        })?;
        invocation_result?;

        store.into_data().finish_outputs()
    }
}

struct HostInput {
    bytes: Vec<u8>,
}

struct PendingOutput {
    contract: ContractId,
    bytes: Vec<u8>,
    emitted_records: Option<u64>,
}

struct HostState {
    inputs: Vec<HostInput>,
    outputs: BTreeMap<u32, PendingOutput>,
    next_output_handle: u32,
    output_bytes: u64,
    maximum_output_bytes: u64,
    allowed_outputs: BTreeSet<ContractId>,
    capabilities: BTreeSet<HostCapability>,
    started: Instant,
    execution_id: String,
    trace_id: String,
    store_limits: StoreLimits,
}

impl HostState {
    #[allow(clippy::too_many_arguments)]
    fn new(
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

    fn finish_outputs(self) -> Result<Vec<ComponentOutput>, ComponentFailure> {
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

async fn prepare_inputs(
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

fn ensure_data_clients(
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
        let postgres = data
            .postgres(&descriptor.required_capabilities)
            .map_err(|error| failure("postgres_unavailable", error.to_string()))?;
        let _ = postgres.pool();
    }
    Ok(())
}

fn effective_timeout(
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

fn runtime_failure(error: wasmtime::Error) -> ComponentFailure {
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

fn host_error(code: abi_host::ErrorCode, message: impl Into<String>) -> abi_host::HostError {
    abi_host::HostError {
        code,
        message: message.into(),
    }
}

fn failure(code: impl Into<String>, message: impl Into<String>) -> ComponentFailure {
    ComponentFailure {
        code: code.into(),
        message: message.into(),
        retryable: false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use abi_host::Host as _;

    fn state(
        capabilities: BTreeSet<HostCapability>,
        maximum_output_bytes: u64,
    ) -> anyhow::Result<HostState> {
        Ok(HostState::new(
            vec![HostInput {
                bytes: b"abcdef".to_vec(),
            }],
            BTreeSet::from([ContractId::declared("records.csv.json")?]),
            capabilities,
            maximum_output_bytes,
            &ExecutionContext::public("execution-test", "trace-test"),
            StoreLimits::default(),
        ))
    }

    #[tokio::test]
    async fn input_handles_require_the_exact_read_capability() -> anyhow::Result<()> {
        let mut denied = state(BTreeSet::new(), 64)?;
        let error = denied
            .read(abi_host::InputHandle { value: 1 }, 0, 3)
            .await
            .expect_err("read without a grant must fail");
        assert_eq!(error.code, abi_host::ErrorCode::PermissionDenied);

        let mut allowed = state(BTreeSet::from([HostCapability::ReadInputObject]), 64)?;
        assert_eq!(
            allowed
                .read(abi_host::InputHandle { value: 1 }, 2, 3)
                .await?,
            b"cde"
        );
        Ok(())
    }

    #[tokio::test]
    async fn output_contracts_and_total_bytes_are_enforced_by_the_host() -> anyhow::Result<()> {
        let mut state = state(BTreeSet::from([HostCapability::WriteOutputObject]), 3)?;
        let error = state
            .create_output("records.undeclared".into())
            .await
            .expect_err("undeclared output must fail");
        assert_eq!(error.code, abi_host::ErrorCode::PermissionDenied);

        let handle = state.create_output("records.csv.json".into()).await?;
        let error = state
            .write(handle, b"four".to_vec())
            .await
            .expect_err("oversized output must fail");
        assert_eq!(error.code, abi_host::ErrorCode::LimitExceeded);

        state.write(handle, b"ok".to_vec()).await?;
        state.finish(handle, 1).await?;
        let outputs = state
            .finish_outputs()
            .map_err(|failure| anyhow::anyhow!("{}: {}", failure.code, failure.message))?;
        assert_eq!(outputs.len(), 1);
        assert_eq!(outputs[0].bytes, Bytes::from_static(b"ok"));
        assert_eq!(outputs[0].emitted_records, 1);
        Ok(())
    }

    #[tokio::test]
    async fn unfinished_outputs_are_not_publishable() -> anyhow::Result<()> {
        let mut state = state(BTreeSet::from([HostCapability::WriteOutputObject]), 64)?;
        let handle = state.create_output("records.csv.json".into()).await?;
        state.write(handle, b"partial".to_vec()).await?;
        let error = state
            .finish_outputs()
            .expect_err("unfinished output must not escape the runtime");
        assert_eq!(error.code, "unfinished_output");
        Ok(())
    }
}
