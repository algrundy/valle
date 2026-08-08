//! Craft coordinates fact creation. It does not parse documents, hold source
//! files in memory, or create facts row-by-row.

mod actors;
mod coordinator;
mod model;
mod ports;

pub use actors::{CandidateCatalogActor, FinalizationActor};
pub use coordinator::{Coordinator, ProcessOutcome};
pub use model::*;
pub use ports::{
    CandidateCatalog, CandidateObjectStore, DerivationEngine, FinalizationStore, PlanProvider,
};
