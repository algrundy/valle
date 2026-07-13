use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};

use anyhow::Context;
use clickhouse::{Client, Row};
use serde::Serialize;
use tracing::info;

use crate::chwrite::{
    config::ClickHouseWriteConfig,
    rows::{CsvRecord, FactRow, InsertDebug},
};

#[derive(Debug, Clone, Default)]
pub struct LoadReport {
    pub facts: u64,
}

impl LoadReport {
    pub fn total_rows(&self) -> u64 {
        self.facts
    }
}

/// Create the single Gumpla fact-ledger table if it does not already exist.
///
/// This is intentionally the only blessed ClickHouse table for the new Gumlang path.
pub async fn ensure_fact_ledger_table(config: &ClickHouseWriteConfig) -> anyhow::Result<()> {
    let client = config.client();
    client
        .query(FACT_LEDGER_DDL)
        .execute()
        .await
        .context("failed to create gumpla.facts fact-ledger table")?;
    Ok(())
}

pub async fn load_fact_dir(
    config: &ClickHouseWriteConfig,
    dir: impl AsRef<Path>,
) -> anyhow::Result<LoadReport> {
    let dir = dir.as_ref();
    let facts_path = dir.join("facts.csv");
    load_fact_csv(config, facts_path).await
}

pub async fn load_fact_csv(
    config: &ClickHouseWriteConfig,
    path: impl AsRef<Path>,
) -> anyhow::Result<LoadReport> {
    let path = path.as_ref();
    let client = config.client();

    ensure_fact_ledger_table(config).await?;

    let facts = load_csv::<FactRow>(&client, "facts", path, config.batch_size).await?;
    Ok(LoadReport { facts })
}

async fn load_csv<T>(
    client: &Client,
    table: &str,
    path: &Path,
    batch_size: usize,
) -> anyhow::Result<u64>
where
    T: Row + Serialize + TryFrom<CsvRecord, Error = anyhow::Error> + std::fmt::Debug + InsertDebug,
{
    info!(table, path = %path.display(), "loading Gumpla fact-ledger CSV into ClickHouse");

    let mut reader = csv::Reader::from_path(path)
        .with_context(|| format!("failed to open CSV: {}", path.display()))?;

    let headers = reader
        .headers()
        .with_context(|| format!("failed to read CSV headers: {}", path.display()))?
        .clone();

    let mut rows = Vec::with_capacity(batch_size);
    let mut written = 0_u64;

    for record in reader.records() {
        let record =
            record.with_context(|| format!("failed to read CSV record: {}", path.display()))?;

        let mapped: HashMap<_, _> = headers
            .iter()
            .zip(record.iter())
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();

        // Skip accidental repeated header rows.
        if mapped
            .get("fact_id")
            .map(|v| v == "fact_id")
            .unwrap_or(false)
        {
            continue;
        }

        rows.push(T::try_from(mapped)?);

        if rows.len() >= batch_size {
            written += write_batch(client, table, &mut rows).await?;
        }
    }

    if !rows.is_empty() {
        written += write_batch(client, table, &mut rows).await?;
    }

    info!(
        table,
        rows = written,
        "finished ClickHouse fact-ledger CSV load"
    );
    Ok(written)
}

async fn write_batch<T>(client: &Client, table: &str, rows: &mut Vec<T>) -> anyhow::Result<u64>
where
    T: Row + Serialize + std::fmt::Debug + InsertDebug,
{
    let count = rows.len() as u64;
    let mut insert = client
        .insert(table)
        .with_context(|| format!("failed to create ClickHouse insert for `{table}`"))?;

    for (idx, row) in rows.iter().enumerate() {
        insert.write(row).await.with_context(|| {
            format!(
                "failed to write row {} into `{}`:\n{}\n{:#?}",
                idx + 1,
                table,
                row.insert_debug(),
                row
            )
        })?;
    }

    insert.end().await.with_context(|| {
        let mut msg = format!(
            "failed to commit ClickHouse insert into `{table}`. batch_len={}",
            rows.len(),
        );

        for (i, row) in rows.iter().take(5).enumerate() {
            msg.push_str(&format!(
                "\n--- batch row {} ---\n{}\n{:#?}\n",
                i + 1,
                row.insert_debug(),
                row,
            ));
        }

        msg
    })?;

    rows.clear();
    Ok(count)
}

const FACT_LEDGER_DDL: &str = r#"
CREATE TABLE IF NOT EXISTS gumpla.facts
(
    fact_id String,

    family LowCardinality(String),
    name LowCardinality(String),

    subject_type LowCardinality(String),
    subject_id String,
    subject_name Nullable(String),

    predicate LowCardinality(String),

    object_type Nullable(String),
    object_id Nullable(String),
    object_name Nullable(String),

    value_string Nullable(String),
    value_number Nullable(Float64),
    value_unit Nullable(String),
    value_date Nullable(DateTime64(3)),

    confidence Float32,

    provenance_json String,
    props_json String,
    flags_json String,

    observed_at DateTime64(3)
)
ENGINE = MergeTree
ORDER BY (family, name, subject_type, subject_id, predicate, observed_at, fact_id)
"#;

fn required_file(dir: &Path, names: &[&str]) -> anyhow::Result<PathBuf> {
    names
        .iter()
        .map(|name| dir.join(name))
        .find(|path| path.exists())
        .ok_or_else(|| {
            anyhow::anyhow!(
                "required CSV not found in {}. tried: {}",
                dir.display(),
                names.join(", ")
            )
        })
}

#[allow(dead_code)]
fn facts_file(dir: &Path) -> anyhow::Result<PathBuf> {
    required_file(dir, &["facts.csv"])
}
