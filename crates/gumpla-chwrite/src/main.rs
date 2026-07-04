use std::path::PathBuf;

use clap::{Parser, Subcommand};
use gumpla_chwrite::{ensure_fact_ledger_table, load_fact_csv, load_fact_dir, ClickHouseWriteConfig};
use tracing_subscriber::EnvFilter;

#[derive(Debug, Parser)]
#[command(name = "gumpla-chwrite")]
#[command(about = "ClickHouse writer for Gumpla fact-ledger CSVs")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Create the Gumpla fact-ledger table if it does not exist.
    InitSchema(ConnectionArgs),

    /// Load a single facts.csv file into ClickHouse.
    LoadFacts {
        /// Path to facts.csv.
        #[arg(long)]
        path: PathBuf,

        #[command(flatten)]
        connection: ConnectionArgs,
    },

    /// Load facts.csv from a directory into ClickHouse.
    LoadFactDir {
        /// Directory containing facts.csv.
        #[arg(long)]
        dir: PathBuf,

        #[command(flatten)]
        connection: ConnectionArgs,
    },

    /// Deprecated old name. Loads facts.csv from a directory.
    LoadStructured {
        /// Directory containing facts.csv.
        #[arg(long)]
        dir: PathBuf,

        #[command(flatten)]
        connection: ConnectionArgs,
    },
}

#[derive(Debug, Clone, Parser)]
struct ConnectionArgs {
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
}

impl ConnectionArgs {
    fn into_config(self) -> anyhow::Result<ClickHouseWriteConfig> {
        let mut ch_config = match self.config {
            Some(path) => ClickHouseWriteConfig::from_toml_file(path)?,
            None => ClickHouseWriteConfig::default(),
        };

        if let Some(url) = self.url { ch_config.url = url; }
        if let Some(database) = self.database { ch_config.database = database; }
        if let Some(user) = self.user { ch_config.user = user; }
        if let Some(password) = self.password { ch_config.password = password; }
        if let Some(batch_size) = self.batch_size { ch_config.batch_size = batch_size.max(1); }

        Ok(ch_config)
    }
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::from_default_env())
        .init();

    let cli = Cli::parse();

    match cli.command {
        Command::InitSchema(connection) => {
            let ch_config = connection.into_config()?;
            ensure_fact_ledger_table(&ch_config).await?;
            println!("initialized Gumpla fact-ledger schema");
        }
        Command::LoadFacts { path, connection } => {
            let ch_config = connection.into_config()?;
            let report = load_fact_csv(&ch_config, path).await?;
            println!("loaded facts into ClickHouse");
            println!("  facts: {}", report.facts);
        }
        Command::LoadFactDir { dir, connection } | Command::LoadStructured { dir, connection } => {
            let ch_config = connection.into_config()?;
            let report = load_fact_dir(&ch_config, dir).await?;
            println!("loaded facts into ClickHouse");
            println!("  facts: {}", report.facts);
        }
    }

    Ok(())
}
