mod aux;
pub mod host;
pub mod proto;


use std::{
    sync::Arc,
};

use async_trait::async_trait;
use vact_host_bindings::{
    exports::virgil::vact::guest as abi_guest, 
};
use valle_core::{
    components::{ComponentDescriptor, },
    context::ExecutionContext,
    jobs::InvocationLimits,
    runtime::{
        CompiledVactComponent, ComponentFailure, ComponentInput, ComponentOutput, VactRuntime,
    },
};
use wasmtime::{
    Store, StoreLimitsBuilder,
    component::{HasSelf, Linker},
};

use crate::adapters::wasm::{aux::{effective_timeout, ensure_data_clients, failure, prepare_inputs, runtime_failure}, host::HostState};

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
            configuration: Vec::new(),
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
                .virgil_vact_guest()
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