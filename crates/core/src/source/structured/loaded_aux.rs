use std::path::{Path, PathBuf};

use crate::source::structured::{loaded::LoadedSource, spec::StructuredSourceSpec};

pub async fn load_source(path: &Path) -> anyhow::Result<LoadedSource> {
    let bytes = tokio::fs::read(path).await?;
    let doc = serde_yaml::from_slice::<serde_yaml::Value>(&bytes)?;
    let spec = serde_yaml::from_value::<StructuredSourceSpec>(doc.clone())?;

    println!("entities spec: {}", spec.entities.len());
    println!("lookups spec: {}", spec.lookups.len());
    println!("topics spec: {}", spec.topics.len());
    println!("facts spec: {}", spec.facts.len());

    Ok(LoadedSource { spec, doc })
}

pub async fn load_source_paths(dir: &Path) -> anyhow::Result<Vec<PathBuf>> {
    let mut out = Vec::new();
    let mut entries = tokio::fs::read_dir(dir).await?;

    while let Some(entry) = entries.next_entry().await? {
        let path = entry.path();
        let is_yaml = path
            .extension()
            .and_then(|s| s.to_str())
            .map(|s| matches!(s, "yml" | "yaml"))
            .unwrap_or(false);

        if is_yaml {
            out.push(path);
        }
    }

    out.sort();
    Ok(out)
}
