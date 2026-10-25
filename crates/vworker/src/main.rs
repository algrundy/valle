use clap::Parser;
use std::time::Duration;

use valle_core::plans::RuntimeLane;
use vworker::{Command, HealthFile, MinioPlanStore, Startup, assemble_service, assemble_system};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .init();

    match Startup::parse().command {
        Command::SuperviseNative { launch } => vworker::local_service::run(&launch).await,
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
            let runner = match source.plan.runtime_lane()? {
                RuntimeLane::System => assemble_system(&bootstrap, source).await?,
                RuntimeLane::Service => assemble_service(&bootstrap, source).await?,
            };
            runner.run().await
        }
        Command::PrepareNativeService(arguments) => {
            // An init container: it prints what it materialized, by id, and
            // exits. The report names no credential.
            let report = vworker::prepare_native_service(&arguments).await?;
            println!("{}", serde_json::to_string_pretty(&report)?);
            Ok(())
        }
        Command::Health(check) => {
            HealthFile::check(
                &check.health_file,
                Duration::from_secs(check.maximum_age_seconds),
            )
            .await?;
            if check.native_service_readiness {
                HealthFile::check_native_service_readiness().await?;
            }
            if check.native_service_liveness {
                HealthFile::check_native_service_liveness().await?;
            }
            Ok(())
        }
    }
}
