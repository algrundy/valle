use std::path::PathBuf;

use anyhow::Result;
use clap::{Parser, Subcommand};

use gumpla_core::source::structured::{
    csv_export::{StructuredCsvExportConfig, export_structured_source_to_csv},
    loaded_aux::load_source,
};

#[derive(Parser)]
#[command(name = "gumpla-ctl")]
#[command(about = "Gumpla control utility")]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    ExportCsv {
        #[arg(long)]
        spec: PathBuf,

        #[arg(long)]
        input: PathBuf,

        #[arg(long)]
        output: PathBuf,

        #[arg(long, default_value_t = 10_000)]
        batch_size: usize,

        #[arg(long)]
        limit: Option<usize>,
    },
}

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();

    match cli.command {
        Commands::ExportCsv {
            spec,
            input,
            output,
            batch_size,
            limit,
        } => {
            let ld = load_source(&spec).await.expect("fuck shit");

            let report = export_structured_source_to_csv(
                &ld.spec,
                StructuredCsvExportConfig {
                    input_path: input,
                    output_dir: output,
                    batch_size,
                    limit,
                },
            )?;

            println!("Source: {}", report.source_id);
            println!("Rows Read: {}", report.rows_read);
            println!("Entities: {}", report.entities_written);
            println!("Aliases: {}", report.aliases_written);
            println!("Topic Memberships: {}", report.topic_memberships_written);
            println!("Facts: {}", report.facts_written);
        }
    }

    Ok(())
}
