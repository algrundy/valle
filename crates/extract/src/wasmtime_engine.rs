use std::{any::Any, sync::Arc};

use async_trait::async_trait;
use proto::{component::ComponentDescriptor, work::WorkEnvelope};
use vartifact::VerifiedArtifact;
use vrun::{CompiledComponent, ComponentEngine, ComponentOutput, ExecutionPolicy};
use wasmtime::{
    Engine, Store,
    component::{Component, Linker, ResourceTable},
};
use wasmtime_wasi::{WasiCtx, WasiCtxBuilder, WasiCtxView, WasiView};

wasmtime::component::bindgen!({
    path: "wit/demo-transform.wit",
    world: "demo-transform"
});

pub struct WasmtimeComponentEngine {
    engine: Engine,
}

impl WasmtimeComponentEngine {
    pub fn new() -> anyhow::Result<Self> {
        let mut configuration = wasmtime::Config::new();
        configuration.wasm_component_model(true);
        configuration.consume_fuel(true);
        Ok(Self {
            engine: Engine::new(&configuration)?,
        })
    }
}

struct CompiledWasmtimeComponent {
    component: Component,
    estimated_bytes: usize,
}

impl CompiledComponent for CompiledWasmtimeComponent {
    fn estimated_bytes(&self) -> usize {
        self.estimated_bytes
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}

struct HostState {
    context: WasiCtx,
    table: ResourceTable,
}

impl WasiView for HostState {
    fn ctx(&mut self) -> WasiCtxView<'_> {
        WasiCtxView {
            ctx: &mut self.context,
            table: &mut self.table,
        }
    }
}

#[async_trait]
impl ComponentEngine for WasmtimeComponentEngine {
    async fn compile(
        &self,
        _descriptor: &ComponentDescriptor,
        artifact: &VerifiedArtifact,
    ) -> anyhow::Result<Arc<dyn CompiledComponent>> {
        let component = Component::from_file(&self.engine, artifact.path())?;
        Ok(Arc::new(CompiledWasmtimeComponent {
            component,
            estimated_bytes: usize::try_from(artifact.size_bytes())?,
        }))
    }

    async fn execute(
        &self,
        component: Arc<dyn CompiledComponent>,
        inputs: &[VerifiedArtifact],
        envelope: &WorkEnvelope,
        policy: &ExecutionPolicy,
    ) -> anyhow::Result<ComponentOutput> {
        anyhow::ensure!(
            inputs.len() == 1,
            "demo transform ABI requires exactly one input artifact"
        );
        anyhow::ensure!(
            inputs[0].size_bytes() <= policy.maximum_memory_bytes,
            "input exceeds the component memory policy"
        );
        let input = tokio::fs::read(inputs[0].path()).await?;
        let compiled = component
            .as_any()
            .downcast_ref::<CompiledWasmtimeComponent>()
            .ok_or_else(|| anyhow::anyhow!("compiled component belongs to another engine"))?;

        let mut linker = Linker::new(&self.engine);
        wasmtime_wasi::p2::add_to_linker_sync(&mut linker)?;
        let mut store = Store::new(
            &self.engine,
            HostState {
                context: WasiCtxBuilder::new().build(),
                table: ResourceTable::new(),
            },
        );
        store.set_fuel(policy.maximum_fuel)?;
        let bindings = DemoTransform::instantiate(&mut store, &compiled.component, &linker)?;
        let result = bindings.call_transform(&mut store, &input)?;
        match result {
            Ok(output) => {
                anyhow::ensure!(
                    u64::try_from(output.bytes.len())? <= policy.maximum_output_bytes,
                    "component output exceeded the stage limit"
                );
                println!(
                    "{}",
                    serde_json::json!({
                        "event": "virgil.extract.transform.v1",
                        "step_id": envelope.step_id,
                        "contract": output.contract,
                        "records": output.records,
                        "bytes_utf8": String::from_utf8_lossy(&output.bytes),
                    })
                );
                Ok(ComponentOutput {
                    objects: Vec::new(),
                    emitted_records: output.records,
                })
            }
            Err(failure) => anyhow::bail!("{}: {}", failure.code, failure.message),
        }
    }
}
