use anyhow::{Context, Result};
use chrono::Utc;
use gumlang::{parse_program, FactExecutor};
use std::path::{Path, PathBuf};

use crate::{
    fact_csv::FactCsvSink,
    messages::PadToChwrite,
    repository::{ObjectRecord, PadRepository, SourceReadyEnvelope},
    repository_sources::RepositorySourceProvider,
};

#[derive(Debug, Clone)]
pub struct SourceReadyReport {
    pub source_key: String,
    pub matching_rules: usize,
    pub rules_run: usize,
    pub handoffs: Vec<PadToChwrite>,
}

/// Record a source-ready file event, find rules that mention its source-key
/// pattern, resolve companion files, run ready rules, and return chwrite
/// handoffs for every emitted facts.csv.
pub fn handle_source_ready(
    repo: &PadRepository,
    envelope: SourceReadyEnvelope,
    output_dir: impl AsRef<Path>,
) -> Result<SourceReadyReport> {
    let source_key = envelope.source_key.clone();
    repo.upsert_object(&ObjectRecord::from(envelope))?;

    let matching_rules = repo.rules_matching_source_key(&source_key)?;
    let output_dir = output_dir.as_ref();
    std::fs::create_dir_all(output_dir)?;

    let mut handoffs = Vec::new();
    for rule in &matching_rules {
        let Some(objects) = repo.resolve_rule_objects(&rule.rule_id)? else {
            continue;
        };

        let gum_source = std::fs::read_to_string(&rule.gum_path)
            .with_context(|| format!("failed to read gum rule `{}`", rule.gum_path.display()))?;
        let program = parse_program(&gum_source)?;

        let batch_id = format!("pad:{}:{}", rule.rule_id, Utc::now().timestamp_millis());
        let facts_path = output_dir.join(format!("{batch_id}.facts.csv"));
        let mut sources = RepositorySourceProvider::new(objects);
        let mut sink = FactCsvSink::create(&facts_path)?;
        let _stats = FactExecutor::execute_program(&program, &mut sources, &mut sink)?;
        let _rows = sink.finish()?;

        handoffs.push(PadToChwrite {
            batch_id,
            source_id: source_key.clone(),
            output_dir: facts_path
                .parent()
                .map(Path::to_path_buf)
                .unwrap_or_else(|| PathBuf::from(".")),
            tables: vec!["facts".to_string()],
            observed_at: Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
        });
    }

    Ok(SourceReadyReport {
        source_key,
        matching_rules: matching_rules.len(),
        rules_run: handoffs.len(),
        handoffs,
    })
}
