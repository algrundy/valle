//! One captured HTTP exchange, as it arrives from the fetcher (Deno,
//! relayed through vproxy) in pieces, and the in-flight assembly of those
//! pieces into a single complete body.
//!
//! vnet never buffers more than one in-flight capture's bytes per
//! `capture_id`, and never spools to disk to reassemble — a chunk just
//! extends the buffer already held for its capture. The ceiling in
//! `CaptureAssembler::new` exists so a single mis-sized or malicious
//! response can't grow one capture's buffer without bound; it is not a
//! general "keep many things in memory" budget.

use std::collections::HashMap;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::error::VnetError;

/// Everything about the request/response exchange that isn't the body
/// itself. This is deliberately close to what a WARC response record's
/// header block already carries (see `warc_record.rs`) — vnet does not
/// keep a separate metadata sidecar, per the earlier decision that doing
/// so would just duplicate what the WARC header already records.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CaptureMetadata {
    pub capture_id: String,
    pub target_uri: String,
    pub fetched_at: DateTime<Utc>,
    pub status_code: u16,
    /// Raw response header lines as received, in order, "Name: value".
    pub response_headers: Vec<String>,
    pub content_type: Option<String>,
    /// Populated when the fetcher can attribute a source IP (Deno's
    /// resolved connection target), omitted otherwise.
    pub ip_address: Option<String>,
}

/// One piece of a capture's body as it arrives from the ingest transport.
/// `sequence` lets the assembler detect gaps or reordering; `is_final`
/// marks the chunk that completes the body.
#[derive(Debug, Clone)]
pub struct IncomingChunk {
    pub capture_id: String,
    pub sequence: u32,
    pub bytes: Vec<u8>,
    pub is_final: bool,
}

/// A capture whose final chunk has arrived: metadata plus the fully
/// assembled body, ready to become a WARC record.
#[derive(Debug, Clone)]
pub struct AssembledCapture {
    pub metadata: CaptureMetadata,
    pub body: Vec<u8>,
}

struct InFlight {
    metadata: CaptureMetadata,
    buffer: Vec<u8>,
    next_sequence: u32,
}

/// Accumulates chunked capture bodies keyed by `capture_id`. One entry per
/// capture currently in flight; entries are removed the moment their final
/// chunk lands and the assembled body is handed to the caller.
pub struct CaptureAssembler {
    in_flight: HashMap<String, InFlight>,
    max_capture_bytes: u64,
}

impl CaptureAssembler {
    /// `max_capture_bytes` bounds any single capture's buffer — pick this
    /// from the largest exhibit/filing you're willing to hold in memory at
    /// once, not from how many captures might be in flight simultaneously.
    pub fn new(max_capture_bytes: u64) -> Self {
        Self {
            in_flight: HashMap::new(),
            max_capture_bytes,
        }
    }

    /// Registers a new in-flight capture. Call once per capture before its
    /// first chunk arrives (the ingest transport's envelope should carry
    /// metadata alongside — or immediately before — chunk zero).
    pub fn begin(&mut self, metadata: CaptureMetadata) {
        self.in_flight.insert(
            metadata.capture_id.clone(),
            InFlight {
                metadata,
                buffer: Vec::new(),
                next_sequence: 0,
            },
        );
    }

    /// Appends one chunk. Returns `Some(AssembledCapture)` once `chunk.is_final`
    /// completes the body; the in-flight entry is removed either way if this
    /// was the final chunk (including on the size-ceiling error path, so a
    /// runaway capture doesn't linger).
    pub fn ingest(
        &mut self,
        chunk: IncomingChunk,
    ) -> Result<Option<AssembledCapture>, VnetError> {
        let entry = self
            .in_flight
            .get_mut(&chunk.capture_id)
            .ok_or_else(|| VnetError::UnknownCapture(chunk.capture_id.clone()))?;

        if chunk.sequence != entry.next_sequence {
            // Out-of-order or duplicate delivery. Fail this capture rather
            // than silently reordering bytes into a corrupt body — WARC
            // records are forensic evidence, not best-effort.
            let expected = entry.next_sequence;
            let capture_id = chunk.capture_id.clone();
            self.in_flight.remove(&capture_id);
            return Err(VnetError::Ingest(format!(
                "capture `{capture_id}` received chunk {} out of order (expected {expected})",
                chunk.sequence
            )));
        }

        let projected = entry.buffer.len() as u64 + chunk.bytes.len() as u64;
        if projected > self.max_capture_bytes {
            let capture_id = chunk.capture_id.clone();
            self.in_flight.remove(&capture_id);
            return Err(VnetError::CaptureTooLarge {
                capture_id,
                limit: self.max_capture_bytes,
            });
        }

        entry.buffer.extend_from_slice(&chunk.bytes);
        entry.next_sequence += 1;

        if !chunk.is_final {
            return Ok(None);
        }

        // Safe: we just matched on Some(entry) above and are consuming it.
        let InFlight {
            metadata, buffer, ..
        } = self.in_flight.remove(&chunk.capture_id).expect("present");
        Ok(Some(AssembledCapture {
            metadata,
            body: buffer,
        }))
    }

    /// Number of captures currently mid-assembly. Exposed for metrics/health
    /// reporting, not used internally.
    pub fn in_flight_count(&self) -> usize {
        self.in_flight.len()
    }
}
