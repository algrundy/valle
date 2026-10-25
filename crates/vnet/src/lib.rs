//! vnet: the capture harvester.
//!
//! Consumes vproxy's capture references from a durable JetStream consumer,
//! verifies the immutable staged bytes against the reference's size and
//! digest, builds and validates a WARC/1.1 response record, batches records
//! into Parquet in the evidence store, commits a capture-ID index entry, and
//! only then emits a durable receipt and ACKs. Nothing here parses page
//! content, talks to Postgres, or knows about the ECS world — that's
//! `valled`/`vworker`'s job once a Parquet batch exists for them to pick up.

pub mod batch;
pub mod config;
pub mod error;
pub mod index;
pub mod ingest;
pub mod pipeline;
pub mod store;
pub mod warc_record;
