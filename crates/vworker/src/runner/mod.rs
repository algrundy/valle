mod common;
mod service;
mod system;

use std::sync::Arc;

pub use common::RunnerConfig;
pub use service::ServiceRunner;
pub use system::SystemRunner;

/// The generic runtime host's two lanes. `vworker` can run either a pooled
/// system or one resident service; which one is decided once, at assembly,
/// by the pinned plan's `RuntimeLane` — never by the running process.
pub enum Runner {
    System(Arc<SystemRunner>),
    Service(Arc<ServiceRunner>),
}

impl Runner {
    pub async fn run(self) -> anyhow::Result<()> {
        match self {
            Self::System(runner) => runner.run().await,
            Self::Service(runner) => runner.run().await,
        }
    }
}
