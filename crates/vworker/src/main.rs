use clap::Parser;
use vworker::{Command, MinioPlanStore, Startup};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .init();

    match Startup::parse().command {
        Command::Check(bootstrap) => {
            let store = MinioPlanStore::from_environment(bootstrap.plan_bucket.clone())?;
            let source = bootstrap.load_plan(&store).await?;
            println!("{}", serde_json::to_string_pretty(&source.summary())?);
            Ok(())
        }
        Command::Run(bootstrap) => {
            let store = MinioPlanStore::from_environment(bootstrap.plan_bucket.clone())?;
            let source = bootstrap.load_plan(&store).await?;
            let summary = serde_json::to_string(&source.summary())?;
            tracing::info!(plan = %summary, cache_root = %bootstrap.cache_root.display(), "validated worker startup plan");
            anyhow::bail!(
                "plan is valid, but the default runtime adapter assembly is not installed yet; use `vworker check` or provide the local/NATS assembler"
            )
        }
    }
}
