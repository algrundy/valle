pub mod chwrite;
pub mod executor;
pub mod fact_csv;
pub mod file_sources;
pub mod flow;
pub mod messages;
pub mod registry;
pub mod repository;
pub mod repository_sources;
pub mod run;
pub mod structured;

pub use executor::{execute_gum_with_registry, PadInstructionExecutor};
pub use fact_csv::FactCsvSink;
pub use file_sources::FileSourceProvider;
pub use flow::{handle_source_ready, SourceReadyReport};
pub use messages::{CaptureToPad, PadToChwrite};
pub use registry::{MemorySourceRegistry, SourceMetadata, SourceRegistry};
pub use repository::{
    ObjectRecord, PadRepository, RuleRecord, RuleSourceRecord, SourceReadyEnvelope,
};
pub use repository_sources::RepositorySourceProvider;
pub use run::{run_gum_file, GumRunReport};
pub use structured::{
    export_structured_source_to_csv, StructuredCsvExportConfig, StructuredCsvExportReport,
    StructuredSourceSpec,
};

use anyhow::Result;
use std::path::PathBuf;

/// Legacy structured export handoff kept temporarily while Gumlang becomes the
/// only fact composition path.
pub fn export_structured_and_prepare_handoff(
    spec: &StructuredSourceSpec,
    input_path: PathBuf,
    output_dir: PathBuf,
    batch_size: usize,
    limit: Option<usize>,
) -> Result<(StructuredCsvExportReport, PadToChwrite)> {
    let report = export_structured_source_to_csv(
        spec,
        StructuredCsvExportConfig {
            input_path,
            output_dir: output_dir.clone(),
            batch_size,
            limit,
        },
    )?;

    let handoff = PadToChwrite {
        batch_id: format!(
            "pad:{}:{}",
            spec.source_id,
            chrono::Utc::now().timestamp_millis()
        ),
        source_id: spec.source_id.clone(),
        output_dir,
        tables: vec!["facts".to_string()],
        observed_at: chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
    };

    Ok((report, handoff))
}
