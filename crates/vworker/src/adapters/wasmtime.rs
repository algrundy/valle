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
        })
    }

    pub fn engine(&self) -> &wasmtime::Engine {
        &self.engine
    }

    pub fn abi(&self) -> VactAbi {
        self.abi
    }
}

// ComponentEngine is deliberately implemented only after WIT bindings are
// selected. The current CSV guest requires demo-transform.wit; production
// requires component-v1.wit plus host-owned input/output handle state.
