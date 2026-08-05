use anyhow::{anyhow, Result};
use csv::{ReaderBuilder, StringRecord};
use virlang::{Program, SourceProvider, SourceRow};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};

/// Thin filesystem-backed source provider for gumlang.
///
/// gumlang owns fact semantics. gumpla-pad only opens declared sources,
/// exposes rows by alias, and lets gumlang bind/join evidence into facts.
#[derive(Debug, Clone)]
pub struct FileSourceProvider {
    sources: HashMap<String, SourceBinding>,
    /// Fully materialized rows by alias.
    ///
    /// This still is not the final streaming design, but it avoids repeatedly
    /// rereading large files while the executor is binding facts.
    cache: HashMap<String, Vec<SourceRow>>,
    /// Lazy lookup indexes.
    ///
    /// alias -> field -> field_value -> row indexes into `cache[alias]`
    indexes: HashMap<String, HashMap<String, HashMap<String, Vec<usize>>>>,
}

#[derive(Debug, Clone)]
struct SourceBinding {
    locator: String,
    path: PathBuf,
    delimiter: u8,
}

impl FileSourceProvider {
    pub fn from_program(program: &Program, base_dir: impl AsRef<Path>) -> Result<Self> {
        let base_dir = base_dir.as_ref();
        let mut sources = HashMap::new();

        for source in &program.sources {
            let path = resolve_path(base_dir, &source.locator);
            let delimiter = guess_delimiter(&source.locator);
            sources.insert(
                source.alias.clone(),
                SourceBinding {
                    locator: source.locator.clone(),
                    path,
                    delimiter,
                },
            );
        }

        Ok(Self {
            sources,
            cache: HashMap::new(),
            indexes: HashMap::new(),
        })
    }

    fn load_alias(&mut self, alias: &str) -> Result<&Vec<SourceRow>> {
        if !self.cache.contains_key(alias) {
            let binding = self
                .sources
                .get(alias)
                .ok_or_else(|| anyhow!("unknown gumlang source alias `{alias}`"))?
                .clone();

            eprintln!(
                "LOAD source alias={alias} path={} delimiter={:?}",
                binding.path.display(),
                binding.delimiter as char
            );

            let rows = read_delimited_rows(&binding.path, binding.delimiter).map_err(|e| {
                anyhow!(
                    "failed to read source `{alias}` at `{}`: {e}",
                    binding.path.display()
                )
            })?;

            eprintln!("LOADED source alias={alias} rows={}", rows.len());
            self.cache.insert(alias.to_string(), rows);
        }

        Ok(self.cache.get(alias).expect("cache populated above"))
    }

    fn ensure_index(&mut self, alias: &str, field: &str) -> Result<()> {
        self.load_alias(alias)?;

        let already_indexed = self
            .indexes
            .get(alias)
            .and_then(|source_indexes| source_indexes.get(field))
            .is_some();
        if already_indexed {
            return Ok(());
        }

        let rows = self
            .cache
            .get(alias)
            .ok_or_else(|| anyhow!("source `{alias}` was not loaded before indexing"))?;

        eprintln!("INDEX source alias={alias} field={field} rows={}", rows.len());

        let mut field_index: HashMap<String, Vec<usize>> = HashMap::new();
        for (idx, row) in rows.iter().enumerate() {
            let key = row.get(field).cloned().unwrap_or_default();
            field_index.entry(key).or_default().push(idx);
        }

        eprintln!(
            "INDEXED source alias={alias} field={field} keys={}",
            field_index.len()
        );

        self.indexes
            .entry(alias.to_string())
            .or_default()
            .insert(field.to_string(), field_index);

        Ok(())
    }
}

impl SourceProvider for FileSourceProvider {
    fn scan_source(&mut self, alias: &str) -> Result<Vec<SourceRow>> {
        Ok(self.load_alias(alias)?.clone())
    }

    fn lookup_source(&mut self, alias: &str, field: &str, value: &str) -> Result<Vec<SourceRow>> {
        self.ensure_index(alias, field)?;

        let Some(source_indexes) = self.indexes.get(alias) else {
            return Ok(Vec::new());
        };
        let Some(field_index) = source_indexes.get(field) else {
            return Ok(Vec::new());
        };
        let Some(row_indexes) = field_index.get(value) else {
            return Ok(Vec::new());
        };
        let Some(rows) = self.cache.get(alias) else {
            return Ok(Vec::new());
        };

        Ok(row_indexes
            .iter()
            .filter_map(|idx| rows.get(*idx).cloned())
            .collect())
    }
}

fn resolve_path(base_dir: &Path, locator: &str) -> PathBuf {
    let path = PathBuf::from(locator);
    if path.is_absolute() {
        path
    } else {
        base_dir.join(path)
    }
}

fn guess_delimiter(locator: &str) -> u8 {
    if locator.ends_with(".tsv") || locator.ends_with(".tab") || locator.ends_with(".txt") {
        b'\t'
    } else if locator.ends_with(".psv") || locator.ends_with(".pipe") {
        b'|'
    } else {
        b','
    }
}

fn read_delimited_rows(path: &Path, delimiter: u8) -> Result<Vec<SourceRow>> {
    let mut rdr = ReaderBuilder::new()
        .delimiter(delimiter)
        .flexible(true)
        .from_path(path)?;

    let headers = rdr.headers()?.clone();
    let mut rows = Vec::new();

    for record in rdr.records() {
        let record = record?;
        rows.push(record_to_row(&headers, &record));
    }

    Ok(rows)
}

fn record_to_row(headers: &StringRecord, record: &StringRecord) -> SourceRow {
    headers
        .iter()
        .zip(record.iter())
        .map(|(h, v)| (h.to_string(), v.to_string()))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guesses_delimiters() {
        assert_eq!(guess_delimiter("num.tsv"), b'\t');
        assert_eq!(guess_delimiter("itcont.txt"), b'\t');
        assert_eq!(guess_delimiter("rows.psv"), b'|');
        assert_eq!(guess_delimiter("rows.csv"), b',');
    }
}
