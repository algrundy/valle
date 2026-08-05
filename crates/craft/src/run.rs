use crate::{FactCsvSink, FileSourceProvider};
use anyhow::Result;
use virlang::{parse_program, FactExecutor};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
pub struct GumRunReport {
    pub gum_path: PathBuf,
    pub output_path: PathBuf,
    pub driver_rows: u64,
    pub bound_rows: u64,
    pub facts_emitted: u64,
    pub rows_written: u64,
}

/// Open a .gum file, read its declared filesystem sources, execute gumlang,
/// and write the single fact-ledger CSV.
pub fn run_gum_file(gum_path: impl AsRef<Path>, output_path: impl AsRef<Path>) -> Result<GumRunReport> {
    let gum_path = gum_path.as_ref();
    let output_path = output_path.as_ref();
    let gum_source = std::fs::read_to_string(gum_path)?;
    let program = parse_program(&gum_source)?;
    let base_dir = gum_path.parent().unwrap_or_else(|| Path::new("."));

    if let Some(parent) = output_path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }

    let mut sources = FileSourceProvider::from_program(&program, base_dir)?;
    let mut sink = FactCsvSink::create(output_path)?;
    let stats = FactExecutor::execute_program(&program, &mut sources, &mut sink)?;
    let rows_written = sink.finish()?;

    Ok(GumRunReport {
        gum_path: gum_path.to_path_buf(),
        output_path: output_path.to_path_buf(),
        driver_rows: stats.driver_rows,
        bound_rows: stats.bound_rows,
        facts_emitted: stats.facts_emitted,
        rows_written,
    })
}
