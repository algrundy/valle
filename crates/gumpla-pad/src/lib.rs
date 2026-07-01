pub mod executor;
pub mod messages;
pub mod registry;
pub mod structured;

use anyhow::Result;
use std::path::PathBuf;

pub use executor::{execute_gum_with_registry, PadInstructionExecutor};
pub use messages::{CaptureToPad, PadToChwrite};
pub use registry::{MemorySourceRegistry, SourceMetadata, SourceRegistry};
pub use structured::{export_structured_source_to_csv, StructuredCsvExportConfig, StructuredCsvExportReport, StructuredSourceSpec};

/// Run the collapsed structured export path and produce the chwrite handoff
/// message. This is the non-scheduler version: capture/pad/chwrite can pass this
/// over channels directly.
pub fn export_structured_and_prepare_handoff(
    spec: &StructuredSourceSpec,
    input_path: PathBuf,
    output_dir: PathBuf,
    batch_size: usize,
    limit: Option<usize>,
) -> Result<(StructuredCsvExportReport, PadToChwrite)> {
    let report = export_structured_source_to_csv(
        spec,
        StructuredCsvExportConfig { input_path, output_dir: output_dir.clone(), batch_size, limit },
    )?;

    let handoff = PadToChwrite {
        batch_id: format!("pad:{}:{}", spec.source_id, chrono::Utc::now().timestamp_millis()),
        source_id: spec.source_id.clone(),
        output_dir,
        tables: vec![
            "entities".to_string(),
            "entity_aliases".to_string(),
            "entity_topic_membership".to_string(),
            "facts".to_string(),
        ],
        observed_at: chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
    };

    Ok((report, handoff))
}
