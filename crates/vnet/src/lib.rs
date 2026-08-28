//! vnet: the capture harvester.
//!
//! Owns exactly two responsibilities — receive a chunked capture from the
//! ingest transport and assemble it into one complete body (`capture`),
//! then turn that body into a standard WARC response record and batch many
//! of those records into Parquet files written to object storage
//! (`warc_record`, `batch`). Nothing here parses filing content, talks to
//! Postgres, or knows about the ECS world — that's `valled`/`vworker`'s
//! job once a Parquet batch exists for them to pick up. Keeping vnet this
//! narrow is deliberate: it's infrastructure, not domain logic.

pub mod batch;
pub mod capture;
pub mod config;
pub mod error;
pub mod ingest;
pub mod pipeline;
pub mod store;
pub mod warc_record;
