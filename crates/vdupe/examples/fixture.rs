//! Generates transport-only fixtures. No chain calls, usable descriptor, or secrets.
#[path = "../tests/common/mod.rs"]
mod fixtures;
use anyhow::{Context, Result};

fn main() -> Result<()> {
    let directory = std::env::args_os()
        .nth(1)
        .context("usage: cargo run -p vdupe --example fixture -- OUTPUT_DIRECTORY")?;
    let directory = std::path::PathBuf::from(directory);
    std::fs::create_dir_all(&directory)?;
    let authority = fixtures::authority();
    std::fs::write(
        directory.join("authority.json"),
        serde_json::to_vec_pretty(&authority)?,
    )?;
    let batch = fixtures::batch(&authority, &['3', '3', '4']);
    for candidate in &batch.candidates {
        let key = authority.key(&candidate.request)?;
        std::fs::write(
            directory.join(format!("{key}.input.json")),
            candidate.request.canonical_bytes()?,
        )?;
        println!("{key}");
    }
    std::fs::write(
        directory.join("batch.json"),
        serde_json::to_vec_pretty(&batch)?,
    )?;
    eprintln!(
        "wrote transport fixtures; replace the placeholder descriptor and store inputs before using a real worker"
    );
    Ok(())
}
