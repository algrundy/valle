use clap::Parser;
use std::time::Duration;

use vworker::{Command, HealthFile, MinioPlanStore, Startup, assemble_worker};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .init();

    match Startup::parse().command {
        Command::Check(bootstrap) => {
            let store: MinioPlanStore =
                MinioPlanStore::from_environment(bootstrap.plan_bucket.clone())?;
            let source = bootstrap.load_plan(&store).await?;
            println!("{}", serde_json::to_string_pretty(&source.summary())?);
            Ok(())
        }
        Command::Run(bootstrap) => {
            let store = MinioPlanStore::from_environment(bootstrap.plan_bucket.clone())?;
            let source = bootstrap.load_plan(&store).await?;
            let summary = serde_json::to_string(&source.summary())?;
            tracing::info!(plan = %summary, cache_root = %bootstrap.cache_root.display(), "validated worker startup plan");
            let worker = assemble_worker(&bootstrap, source).await?;
            worker.run().await
        }
        Command::Health(check) => {
            HealthFile::check(
                &check.health_file,
                Duration::from_secs(check.maximum_age_seconds),
            )
            .await
        }
    }
}
