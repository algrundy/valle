use anyhow::{anyhow, Result};
use csv::{ReaderBuilder, StringRecord};
use virlang::{SourceProvider, SourceRow};
use std::{collections::HashMap, path::PathBuf};

use crate::repository::ObjectRecord;

/// SourceProvider backed by resolved repository objects.
///
/// For V1 this opens local paths. When MinIO lands, object_key/bucket can be
/// read through an object client and this provider can stay behind the same
/// gumlang trait.
#[derive(Debug, Clone)]
pub struct RepositorySourceProvider {
    objects: HashMap<String, ObjectRecord>,
    cache: HashMap<String, Vec<SourceRow>>,
}

impl RepositorySourceProvider {
    pub fn new(objects: impl IntoIterator<Item = (String, ObjectRecord)>) -> Self {
        Self {
            objects: objects.into_iter().collect(),
            cache: HashMap::new(),
        }
    }

    fn load_alias(&mut self, alias: &str) -> Result<Vec<SourceRow>> {
        if let Some(rows) = self.cache.get(alias) {
            return Ok(rows.clone());
        }

        let object = self
            .objects
            .get(alias)
            .ok_or_else(|| anyhow!("no resolved object for gum source alias `{alias}`"))?
            .clone();

        let path = object
            .local_path
            .clone()
            .unwrap_or_else(|| PathBuf::from(&object.object_key));
        let delimiter = delimiter_byte(object.delimiter.as_deref(), &object.object_key);
        let rows = read_delimited_rows(&path, delimiter, object.has_headers)
            .map_err(|e| anyhow!("failed to read `{}` for alias `{alias}`: {e}", path.display()))?;
        self.cache.insert(alias.to_string(), rows.clone());
        Ok(rows)
    }
}

impl SourceProvider for RepositorySourceProvider {
    fn scan_source(&mut self, alias: &str) -> Result<Vec<SourceRow>> {
        self.load_alias(alias)
    }

    fn lookup_source(&mut self, alias: &str, field: &str, value: &str) -> Result<Vec<SourceRow>> {
        let rows = self.load_alias(alias)?;
        Ok(rows
            .into_iter()
            .filter(|row| row.get(field).map(String::as_str) == Some(value))
            .collect())
    }
}

fn delimiter_byte(delimiter: Option<&str>, object_key: &str) -> u8 {
    match delimiter {
        Some("\\t") | Some("tab") | Some("tsv") => b'\t',
        Some("|") | Some("pipe") => b'|',
        Some(",") | Some("csv") => b',',
        Some(s) if s.len() == 1 => s.as_bytes()[0],
        _ if object_key.ends_with(".tsv") || object_key.ends_with(".txt") => b'\t',
        _ if object_key.ends_with(".psv") || object_key.ends_with(".pipe") => b'|',
        _ => b',',
    }
}

fn read_delimited_rows(path: &std::path::Path, delimiter: u8, has_headers: bool) -> Result<Vec<SourceRow>> {
    let mut rdr = ReaderBuilder::new()
        .delimiter(delimiter)
        .flexible(true)
        .has_headers(has_headers)
        .from_path(path)?;

    let mut rows = Vec::new();

    if has_headers {
        let headers = rdr.headers()?.clone();
        for record in rdr.records() {
            let record = record?;
            rows.push(record_to_row(&headers, &record));
        }
    } else {
        for record in rdr.records() {
            let record = record?;
            let headers = generated_headers(record.len());
            rows.push(record_to_row(&headers, &record));
        }
    }

    Ok(rows)
}

fn generated_headers(width: usize) -> StringRecord {
    StringRecord::from((0..width).map(|i| format!("col{i}")).collect::<Vec<_>>())
}

fn record_to_row(headers: &StringRecord, record: &StringRecord) -> SourceRow {
    headers
        .iter()
        .zip(record.iter())
        .map(|(h, v)| (h.to_string(), v.to_string()))
        .collect()
}
