/// The ABI is explicit because the current Vact CSV proof and the production
/// handle-based world are not wire-compatible.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VactAbi {
    DemoV0_1,
    ComponentV1,
}

pub struct WasmtimeVactEngine {
    engine: wasmtime::Engine,
    abi: VactAbi,
    data: Arc<DataClients>,
}

impl WasmtimeVactEngine {
    pub fn new(abi: VactAbi) -> anyhow::Result<Self> {
        let mut config = wasmtime::Config::new();
        config.wasm_component_model(true);
        config.consume_fuel(true);
        config.epoch_interruption(true);
        Ok(Self {
            engine: wasmtime::Engine::new(&config)?,
            abi,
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

    pub fn abi(&self) -> VactAbi {
        self.abi
    }
}

#[async_trait]
impl ComponentEngine for WasmtimeVactEngine {
    async fn compile(
        &self,
        _descriptor: &ComponentDescriptor,
        component: &VerifiedArtifact,
    ) -> anyhow::Result<Arc<RuntimeComponent>> {
        let compiled = wasmtime::component::Component::from_file(&self.engine, component.path())?;
        Ok(Arc::new(compiled))
    }

    async fn execute(
        &self,
        component: Arc<RuntimeComponent>,
        _inputs: &[VerifiedArtifact],
        descriptor: &ComponentDescriptor,
        _limits: &InvocationLimits,
        _execution: &ExecutionContext,
    ) -> Result<Vec<ComponentOutput>, ComponentFailure> {
        if component
            .downcast_ref::<wasmtime::component::Component>()
            .is_none()
        {
            return Err(failure(
                "invalid_compiled_component",
                "engine cache type mismatch",
            ));
        }

        // The clients are deliberately resolved against the descriptor's
        // already-authorized effective grants. The eventual component-v1 WIT
        // host functions use these same checks and never receive raw pools.
        if descriptor
            .required_capabilities
            .contains(&virgil_core::components::HostCapability::ReadClickhouse)
        {
            self.data
                .clickhouse(&descriptor.required_capabilities)
                .map_err(|error| failure("clickhouse_unavailable", error.to_string()))?;
        }
        if descriptor
            .required_capabilities
            .contains(&virgil_core::components::HostCapability::ReadPostgres)
        {
            let postgres = self
                .data
                .postgres(&descriptor.required_capabilities)
                .map_err(|error| failure("postgres_unavailable", error.to_string()))?;
            let _ = postgres.pool();
        }

        Err(failure(
            "vact_abi_not_linked",
            match self.abi {
                VactAbi::DemoV0_1 => "the demo Vact WIT bindings are not present in this crate",
                VactAbi::ComponentV1 => {
                    "component-v1 WIT must be selected before invocation can be linked"
                }
            },
        ))
    }
}

fn failure(code: impl Into<String>, message: impl Into<String>) -> ComponentFailure {
    ComponentFailure {
        code: code.into(),
        message: message.into(),
        retryable: false,
    }
}
use std::sync::Arc;

use async_trait::async_trait;
use virgil_core::{
    artifacts::VerifiedArtifact,
    components::ComponentDescriptor,
    context::ExecutionContext,
    jobs::InvocationLimits,
    runtime::{ComponentEngine, ComponentFailure, ComponentOutput, RuntimeComponent},
};

use super::DataClients;
