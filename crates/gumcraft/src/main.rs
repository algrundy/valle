use anyhow::Result;
use chrono::Utc;
use clap::{Parser, Subcommand};
use gumpla_pad::{handle_source_ready, run_gum_file, PadRepository, SourceReadyEnvelope};
use std::path::PathBuf;

#[derive(Parser)]
#[command(name = "gumpla-pad")]
#[command(about = "Run Gumlang fact plans and emit canonical fact-ledger CSV")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Execute a .gum file against local declared sources and write facts.csv.
    RunGum {
        /// Path to the .gum file.
        gum: String,

        /// Output facts CSV path.
        #[arg(short, long, default_value = "facts.csv")]
        out: String,
    },

    /// Initialize the pad SQLite repository.
    InitDb {
        #[arg(long, default_value = "gumpla-pad.sqlite")]
        db: String,
    },

    /// Register a gumlang rule file in the pad repository.
    RegisterRule {
        #[arg(long, default_value = "gumpla-pad.sqlite")]
        db: String,

        #[arg(long)]
        rule_id: String,

        #[arg(long)]
        gum: String,
    },

    /// Record a file-aware source-ready event and run any now-ready matching rules.
    SourceReady {
        #[arg(long, default_value = "gumpla-pad.sqlite")]
        db: String,

        #[arg(long)]
        source_key: String,

        #[arg(long, default_value = "local")]
        bucket: String,

        #[arg(long)]
        object_key: String,

        #[arg(long)]
        local_path: Option<String>,

        #[arg(long)]
        format: Option<String>,

        #[arg(long)]
        delimiter: Option<String>,

        #[arg(long, default_value_t = true)]
        has_headers: bool,

        #[arg(long)]
        content_sha256: Option<String>,

        #[arg(long, default_value = "target/gumpla-pad")]
        out_dir: String,
    },
}

fn main() -> Result<()> {
    let cli = Cli::parse();

    match cli.command {
        Command::RunGum { gum, out } => {
            let report = run_gum_file(gum, out)?;
            eprintln!(
                "gumpla-pad wrote {} facts to {} (driver_rows={}, bound_rows={})",
                report.rows_written,
                report.output_path.display(),
                report.driver_rows,
                report.bound_rows
            );
        }
        Command::InitDb { db } => {
            let _repo = PadRepository::open(&db)?;
            eprintln!("initialized pad repository at {db}");
        }
        Command::RegisterRule { db, rule_id, gum } => {
            let repo = PadRepository::open(&db)?;
            let rule = repo.register_rule_file(&rule_id, &gum)?;
            eprintln!(
                "registered rule {} as {}.{} from {}",
                rule.rule_id,
                rule.family,
                rule.name,
                rule.gum_path.display()
            );
        }
        Command::SourceReady {
            db,
            source_key,
            bucket,
            object_key,
            local_path,
            format,
            delimiter,
            has_headers,
            content_sha256,
            out_dir,
        } => {
            let repo = PadRepository::open(&db)?;
            let envelope = SourceReadyEnvelope {
                source_key,
                bucket,
                object_key,
                local_path: local_path.map(PathBuf::from),
                format,
                delimiter,
                has_headers,
                content_sha256,
                observed_at: Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
            };
            let report = handle_source_ready(&repo, envelope, out_dir)?;
            eprintln!(
                "source {} matched {} rule(s), ran {} rule(s)",
                report.source_key, report.matching_rules, report.rules_run
            );
            for handoff in report.handoffs {
                eprintln!(
                    "chwrite handoff batch={} output_dir={} tables={:?}",
                    handoff.batch_id,
                    handoff.output_dir.display(),
                    handoff.tables
                );
            }
        }
    }

    Ok(())
}
