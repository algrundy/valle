use crate::{
    config::{JoinKind, PadConfig, delimiter_byte},
    key::{Row, compound_key, record_to_row},
};
use anyhow::{Result, anyhow};
use csv::{ReaderBuilder, WriterBuilder};
use std::collections::HashMap;

type NamespacedRow = HashMap<String, String>;

pub fn run(cfg: PadConfig) -> Result<()> {
    let base_input = cfg
        .inputs
        .get(&cfg.base)
        .ok_or_else(|| anyhow!("base input not found: {}", cfg.base))?;

    let mut join_indexes = HashMap::new();

    for join in &cfg.joins {
        let input = cfg
            .inputs
            .get(&join.input)
            .ok_or_else(|| anyhow!("join input not found: {}", join.input))?;

        let right_fields = join
            .on
            .values()
            .map(|s| strip_namespace(s).1.to_string())
            .collect::<Vec<_>>();

        let index = load_index(&join.input, &input.path, &input.delimiter, &right_fields)?;
        join_indexes.insert(join.input.clone(), index);
    }

    let mut rdr = ReaderBuilder::new()
        .delimiter(delimiter_byte(&base_input.delimiter))
        .flexible(true)
        .from_path(&base_input.path)?;

    let headers = rdr.headers()?.clone();

    let mut wtr = WriterBuilder::new()
        .delimiter(delimiter_byte(&cfg.output.delimiter))
        .from_path(&cfg.output.path)?;

    wtr.write_record(cfg.output.fields.iter().map(|f| f.as_str()))?;

    for result in rdr.records() {
        let record = result?;
        let base_row = record_to_row(&headers, &record);

        let mut merged = namespace_row(&cfg.base, &base_row);
        let mut drop_row = false;

        for join in &cfg.joins {
            let left_fields = join
                .on
                .keys()
                .map(|s| strip_namespace(s).1.to_string())
                .collect::<Vec<_>>();

            let key = compound_key(&base_row, &left_fields)?;

            let index = join_indexes
                .get(&join.input)
                .ok_or_else(|| anyhow!("missing join index: {}", join.input))?;

            match index.get(&key) {
                Some(right_row) => {
                    merged.extend(right_row.clone());
                }
                None => {
                    if matches!(join.kind, Some(JoinKind::Inner)) {
                        drop_row = true;
                        break;
                    }
                }
            }
        }

        if drop_row {
            continue;
        }

        let out = cfg
            .output
            .fields
            .iter()
            .map(|field| merged.get(field).cloned().unwrap_or_default())
            .collect::<Vec<_>>();

        wtr.write_record(out)?;
    }

    wtr.flush()?;
    eprintln!("wrote {}", cfg.output.path);

    Ok(())
}

fn load_index(
    namespace: &str,
    path: &str,
    delimiter: &str,
    key_fields: &[String],
) -> Result<HashMap<String, NamespacedRow>> {
    let mut rdr = ReaderBuilder::new()
        .delimiter(delimiter_byte(delimiter))
        .flexible(true)
        .from_path(path)?;

    let headers = rdr.headers()?.clone();
    let mut index = HashMap::new();

    for result in rdr.records() {
        let record = result?;
        let row = record_to_row(&headers, &record);
        let key = compound_key(&row, key_fields)?;
        index.insert(key, namespace_row(namespace, &row));
    }

    Ok(index)
}

fn namespace_row(namespace: &str, row: &Row) -> NamespacedRow {
    row.iter()
        .map(|(k, v)| (format!("{namespace}.{k}"), v.clone()))
        .collect()
}

fn strip_namespace(field: &str) -> (&str, &str) {
    field.split_once('.').unwrap_or(("", field))
}
