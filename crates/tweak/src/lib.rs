//! Tweak turns committed documents and facts into derived read models.
//! It owns orchestration, checkpoints, and retries; ClickHouse and Tantivy
//! adapters own the actual enrichment work.

mod actors;
mod coordinator;
mod model;
mod ports;

pub use actors::WorkStateActor;
pub use coordinator::{ProcessReport, Tweak};
pub use model::*;
pub use ports::{AnalyticsEngine, SearchIndexer, WorkStateStore};
