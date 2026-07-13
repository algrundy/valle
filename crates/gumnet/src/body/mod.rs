use sha2::{Digest, Sha256};

#[derive(Debug, Clone)]
pub struct BodyResult {
    pub bytes: Vec<u8>,
    pub size: u64,
    pub sha256: String,
    pub truncated: bool,
}

/// Temporary in-memory body accumulator.
///
/// This is intentionally boring. Capture state can later swap this for a
/// streaming body store, but gumpla-capture no longer does local spool-file
/// orchestration. The rolling WARC writer is the durable artifact path.
#[derive(Debug, Default)]
pub struct BodyBuffer {
    bytes: Vec<u8>,
    hasher: Sha256,
    size: u64,
    closed: bool,
    truncated: bool,
}

impl BodyBuffer {
    pub fn new() -> Self {
        Self {
            bytes: Vec::new(),
            hasher: Sha256::new(),
            size: 0,
            closed: false,
            truncated: false,
        }
    }

    pub fn write_chunk(&mut self, chunk: &[u8]) {
        if self.closed || chunk.is_empty() {
            return;
        }

        self.hasher.update(chunk);
        self.size += chunk.len() as u64;
        self.bytes.extend_from_slice(chunk);
    }

    pub fn finish(&mut self) -> BodyResult {
        self.closed = true;
        let digest = self.hasher.clone().finalize();

        BodyResult {
            bytes: std::mem::take(&mut self.bytes),
            size: self.size,
            sha256: hex::encode(digest),
            truncated: self.truncated,
        }
    }
}
