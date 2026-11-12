//! Execution of jobs authorized by pinned Valle plans.
//!
//! `bootstrap`/`runtime_assembly` build a worker; `authorizer` and `executor`
//! handle Wasm work, while `native_service_executor` invokes a resident service.
//! Both runner lanes share delivery/retry mechanics in `runner::common`.
//! Native outputs are already stored references; Wasm outputs are materialized
//! through host-owned I/O. Valled owns deployment and scheduling authority.

pub mod adapters;
mod authorizer;
mod bootstrap;
mod component_cache;
mod error;
mod executor;
mod health;
mod native_service_executor;
mod plan_store;
mod runner;
mod runtime_assembly;
pub mod service_resources;

pub use adapters::{
    DEFAULT_HANDSHAKE_BUDGET, INTERNAL_PRINCIPAL_ID, INTERNAL_SPACE_ID, IdentityError,
    NativeServiceClient,
};
pub use authorizer::PinnedPlanAuthorizer;
pub use bootstrap::{
    Command, HealthCheck, PlanObjectRef, PlanSource, PrepareNativeService, Startup, WorkerBootstrap,
};
pub use error::WorkerError;
pub use executor::{AuthorizedComponent, ComponentExecutor};
pub use health::HealthFile;
pub use native_service_executor::NativeServiceExecutor;
pub use plan_store::{MinioPlanStore, PlanBlobStore};
pub use runner::{Runner, RunnerConfig, ServiceRunner, SystemRunner};
pub use runtime_assembly::{assemble_service, assemble_system};
pub use service_resources::{PreparationReport, prepare_native_service};
