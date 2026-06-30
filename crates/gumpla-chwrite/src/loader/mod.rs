use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};

use anyhow::{Context, bail};
use clickhouse::{Client, Row};
use serde::Serialize;
use tracing::info;

use crate::{
    config::ClickHouseWriteConfig,
    rows::{CsvRecord, EntityRow, EntityTopicMembershipRow, FactRow, InsertDebug},
};

#[derive(Debug, Clone, Default)]
pub struct LoadReport {
    pub entities: u64,
    pub entity_aliases: u64,
    pub entity_topic_memberships: u64,
    pub facts: u64,
}

impl LoadReport {
    pub fn total_rows(&self) -> u64 {
        self.entities + self.entity_aliases + self.entity_topic_memberships + self.facts
    }
}

pub async fn load_structured_csv_dir(
    config: &ClickHouseWriteConfig,
    dir: impl AsRef<Path>,
) -> anyhow::Result<LoadReport> {
    let dir = dir.as_ref();
    let client = config.client();

    let entities_path = required_file(dir, &["entities.csv"])?;
    let aliases_path = optional_file(dir, &["entity_aliases.csv"]);
    let memberships_path = optional_file(
        dir,
        &[
            "entity_topic_membership.csv",
            "entity_topic_memberships.csv",
        ],
    );
    let facts_path = optional_file(dir, &["facts.csv"]);

    let entities =
        load_csv::<EntityRow>(&client, "entities", &entities_path, config.batch_size).await?;

    // let entity_aliases = match aliases_path {
    //     Some(path) => {
    //         load_csv::<EntityAliasRow>(&client, "entity_aliases", &path, config.batch_size).await?
    //     }
    //     None => 0,
    // };

    let entity_topic_memberships = match memberships_path {
        Some(path) => {
            load_csv::<EntityTopicMembershipRow>(
                &client,
                "entity_topic_membership",
                &path,
                config.batch_size,
            )
            .await?
        }
        None => 0,
    };

    let facts = match facts_path {
        Some(path) => load_csv::<FactRow>(&client, "facts", &path, config.batch_size).await?,
        None => 0,
    };

    Ok(LoadReport {
        entities,
        entity_aliases: 0, // entity_aliases,
        entity_topic_memberships,
        facts,
    })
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
    info!(table, path = %path.display(), "loading structured CSV into ClickHouse");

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

        // skip repeated header rows — check one known column
        if mapped
            .get("entity_id")
            .map(|v| v == "entity_id")
            .unwrap_or(false)
            || mapped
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

    info!(table, rows = written, "finished ClickHouse CSV load");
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
                "failed to write row {} into `{}`: {:?}",
                idx + 1,
                table,
                row
            )
        })?;
    }

    insert.end().await.with_context(|| {
        let clickhouse_row = 1356usize;
        let idx = clickhouse_row.saturating_sub(1);

        let start = idx.saturating_sub(3);
        let end = (idx + 4).min(rows.len());

        let mut msg = format!(
            "failed to commit ClickHouse insert into `{table}`. batch_len={}. rows_{}..{}:\n",
            rows.len(),
            start + 1,
            end,
        );

        for i in start..end {
            msg.push_str(&format!(
                "\n--- batch row {} ---\n{}\n{:#?}\n",
                i + 1,
                rows[i].insert_debug(),
                rows[i],
            ));
        }

        msg
    })?;

    rows.clear();
    Ok(count)
}

fn required_file(dir: &Path, names: &[&str]) -> anyhow::Result<PathBuf> {
    match optional_file(dir, names) {
        Some(pb) => Ok(pb),
        None => {
            bail!(
                "required CSV not found in {}. tried: {}",
                dir.display(),
                names.join(", ")
            )
        }
    }
}

fn optional_file(dir: &Path, names: &[&str]) -> Option<PathBuf> {
    names
        .iter()
        .map(|name| dir.join(name))
        .find(|path| path.exists())
}
