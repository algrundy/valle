//! The still-open integration seam: how a chunked capture actually arrives
//! from Deno (relayed through vproxy) into vnet.
//!
//! Deliberately a trait, not a concrete NATS/gRPC/HTTP client, because the
//! wire contract between vproxy and vnet hasn't been decided yet. Wiring
//! vnet up to whatever that turns out to be is: implement `ChunkSource`,
//! swap the adapter constructed in `main.rs`. Everything downstream of
//! this trait (`capture.rs`, `warc_record.rs`, `batch.rs`) is decided and
//! doesn't change when this does.
//!
//! `NatsChunkSource` is a placeholder implementation, not a claim that
//! NATS is the final answer for the vproxy->vnet hop — it exists so the
//! crate has one working adapter to run against locally, matching how
//! `vworker`/`valled` already lean on `async-nats` for their own transport.

use async_trait::async_trait;
use serde::{Deserialize, Serialize};

use crate::capture::{CaptureMetadata, IncomingChunk};
use crate::error::VnetError;

/// One inbound event from the ingest transport: either the start of a new
/// capture (metadata only, no bytes yet) or the next chunk of one already
/// begun. Kept as an enum rather than two separate channels so a single
/// `ChunkSource` implementation can preserve arrival order across both.
#[derive(Debug, Clone)]
pub enum IngestEvent {
    Begin(CaptureMetadata),
    Chunk(IncomingChunk),
}

#[async_trait]
pub trait ChunkSource: Send + Sync {
    /// Blocks until the next event is available. `Ok(None)` means the
    /// source is exhausted / shutting down cleanly; the harvester's run
    /// loop should stop rather than busy-poll.
    async fn next_event(&mut self) -> Result<Option<IngestEvent>, VnetError>;
}

/// Wire envelope for the placeholder NATS adapter. If vproxy ends up
/// speaking NATS for real, this is a reasonable starting shape — a begin
/// envelope carries `metadata` and no `chunk`, a data envelope carries
/// `chunk` and no `metadata`.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct WireEnvelope {
    metadata: Option<CaptureMetadata>,
    chunk: Option<WireChunk>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct WireChunk {
    capture_id: String,
    sequence: u32,
    // Plain `Vec<u8>` serializes as a JSON array of numbers via serde_json —
    // correct but wasteful for real chunk traffic. A real wire format should
    // either move to a binary-friendly envelope (NATS headers + raw payload
    // bytes, no JSON wrapping the body) or add `serde_bytes` and base64/raw
    // framing before this sees real throughput.
    bytes: Vec<u8>,
    is_final: bool,
}

pub struct NatsChunkSource {
    subscriber: async_nats::Subscriber,
}

impl NatsChunkSource {
    pub async fn connect(nats_url: &str, subject: &str) -> Result<Self, VnetError> {
        let client = async_nats::connect(nats_url)
            .await
            .map_err(|error| VnetError::Ingest(error.to_string()))?;
        let subscriber = client
            .subscribe(subject.to_owned())
            .await
            .map_err(|error| VnetError::Ingest(error.to_string()))?;
        Ok(Self { subscriber })
    }
}

#[async_trait]
impl ChunkSource for NatsChunkSource {
    async fn next_event(&mut self) -> Result<Option<IngestEvent>, VnetError> {
        use futures_util::StreamExt;

        let Some(message) = self.subscriber.next().await else {
            return Ok(None);
        };
        let envelope: WireEnvelope = serde_json::from_slice(&message.payload)
            .map_err(|error| VnetError::Ingest(format!("malformed ingest envelope: {error}")))?;

        match (envelope.metadata, envelope.chunk) {
            (Some(metadata), None) => Ok(Some(IngestEvent::Begin(metadata))),
            (None, Some(chunk)) => Ok(Some(IngestEvent::Chunk(IncomingChunk {
                capture_id: chunk.capture_id,
                sequence: chunk.sequence,
                bytes: chunk.bytes,
                is_final: chunk.is_final,
            }))),
            _ => Err(VnetError::Ingest(
                "ingest envelope must carry exactly one of `metadata` or `chunk`".into(),
            )),
        }
    }
}
