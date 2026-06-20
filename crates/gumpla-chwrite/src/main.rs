use std::path::PathBuf;

use clap::{Parser, Subcommand};
use gumpla_chwrite::{load_structured_csv_dir, ClickHouseWriteConfig};
use tracing_subscriber::EnvFilter;

#[derive(Debug, Parser)]
#[command(name = "gumpla-chwrite")]
#[command(about = "ClickHouse writer utilities for Gumpla canonical tables")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Load normalized structured-export CSVs into existing ClickHouse tables.
    LoadStructured {
        /// Directory containing entities.csv, entity_aliases.csv, entity_topic_membership(s).csv, and facts.csv.
        #[arg(long)]
        dir: PathBuf,

        /// TOML config for ClickHouse connection.
        #[arg(long)]
        config: Option<PathBuf>,

        /// ClickHouse HTTP URL. Overrides config when present.
        #[arg(long, env = "GUMPLA_CLICKHOUSE_URL")]
        url: Option<String>,

        /// ClickHouse database. Overrides config when present.
        #[arg(long, env = "GUMPLA_CLICKHOUSE_DATABASE")]
        database: Option<String>,

        /// ClickHouse user. Overrides config when present.
        #[arg(long, env = "GUMPLA_CLICKHOUSE_USER")]
        user: Option<String>,

        /// ClickHouse password. Overrides config when present.
        #[arg(long, env = "GUMPLA_CLICKHOUSE_PASSWORD")]
        password: Option<String>,

        /// Rows per insert batch. Overrides config when present.
        #[arg(long, env = "GUMPLA_CLICKHOUSE_BATCH_SIZE")]
        batch_size: Option<usize>,
    },
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::from_default_env())
        .init();

    let cli = Cli::parse();

    match cli.command {
        Command::LoadStructured { dir, config, url, database, user, password, batch_size } => {
            let mut ch_config = match config {
                Some(path) => ClickHouseWriteConfig::from_toml_file(path)?,
                None => ClickHouseWriteConfig::default(),
            };

            if let Some(url) = url { ch_config.url = url; }
            if let Some(database) = database { ch_config.database = database; }
            if let Some(user) = user { ch_config.user = user; }
            if let Some(password) = password { ch_config.password = password; }
            if let Some(batch_size) = batch_size { ch_config.batch_size = batch_size.max(1); }

            let report = load_structured_csv_dir(&ch_config, dir).await?;

            println!("loaded structured CSVs into ClickHouse");
            println!("  entities: {}", report.entities);
            println!("  entity_aliases: {}", report.entity_aliases);
            println!("  entity_topic_memberships: {}", report.entity_topic_memberships);
            println!("  facts: {}", report.facts);
            println!("  total: {}", report.total_rows());
        }
    }

    Ok(())
}
