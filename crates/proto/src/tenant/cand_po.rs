use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CandidatePartitionObject {
    pub bucket: String,
    pub object_key: String,
    pub checksum_blake3: String,
    pub rows: u64,
    pub bytes: u64,
}