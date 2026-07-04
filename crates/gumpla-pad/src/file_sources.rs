use anyhow::{anyhow, Result};
use csv::{ReaderBuilder, StringRecord};
use gumlang::{Program, SourceProvider, SourceRow};
use std::{collections::HashMap, path::{Path, PathBuf}};

/// Thin filesystem-backed source provider for gumlang.
///
/// gumlang owns fact semantics. gumpla-pad only opens declared sources,
/// exposes rows by alias, and lets gumlang bind/join evidence into facts.
#[derive(Debug, Clone)]
pub struct FileSourceProvider {
    sources: HashMap<String, SourceBinding>,
    cache: HashMap<String, Vec<SourceRow>>,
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
        })
    }

    fn load_alias(&mut self, alias: &str) -> Result<Vec<SourceRow>> {
        if let Some(rows) = self.cache.get(alias) {
            return Ok(rows.clone());
        }

        let binding = self
            .sources
            .get(alias)
            .ok_or_else(|| anyhow!("unknown gumlang source alias `{alias}`"))?
            .clone();

        let rows = read_delimited_rows(&binding.path, binding.delimiter)
            .map_err(|e| anyhow!("failed to read source `{alias}` at `{}`: {e}", binding.path.display()))?;

        self.cache.insert(alias.to_string(), rows.clone());
        Ok(rows)
    }
}

impl SourceProvider for FileSourceProvider {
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
