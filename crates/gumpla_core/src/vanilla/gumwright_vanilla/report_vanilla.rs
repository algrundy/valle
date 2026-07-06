#[derive(Debug)]
pub struct GumcraftVerifyReport {
    pub root: String,
    pub manifest_exists: bool,
    pub checksums_exists: bool,
    pub layout_ok: bool,
}

#[derive(Debug)]
pub struct GumcraftInspectReport {
    pub root: String,
    pub manifest_exists: bool,
    pub checksums_exists: bool,
    pub nodes_dir_exists: bool,
    pub relationships_dir_exists: bool,
    pub headers_dir_exists: bool,
}

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GenerateGumcraftReport {
    pub gumcraft_id: String,
    pub out_dir: String,

    pub node_file_count: usize,
    pub relationship_file_count: usize,
    pub header_file_count: usize,

    pub total_files: usize,

    pub bytes_written: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImportGumcraftReport {
    pub gumcraft_id: String,
    pub database: String,

    pub node_file_count: usize,
    pub relationship_file_count: usize,
    pub header_file_count: usize,

    pub total_files: usize,
    pub imported: bool,
}

// struct ImportExecutionResult {
//     exit_code: Option<i32>,
// }
