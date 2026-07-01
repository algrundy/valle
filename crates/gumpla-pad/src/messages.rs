use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// Message from gumpla-capture to gumpla-pad.
///
/// Capture owns artifact acquisition. Pad owns composition into canonical CSV.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CaptureToPad {
    pub source_id: String,
    pub artifact_id: String,
    pub bucket: String,
    pub object_key: String,
    pub local_path: Option<PathBuf>,
    pub media_type: String,
    pub observed_at: String,
}

/// Message from gumpla-pad to gumpla-chwrite.
///
/// Chwrite should not care about gumlang. It just needs to know where the
/// canonical CSV batch is and which tables are present.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PadToChwrite {
    pub batch_id: String,
    pub source_id: String,
    pub output_dir: PathBuf,
    pub tables: Vec<String>,
    pub observed_at: String,
}
