use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use anyhow::{Context, Result, ensure};
use async_nats::jetstream::{self, stream};
use clap::{Parser, Subcommand};
use valle_core::{
    components::ContractId,
    context::{DataScope, TenantContext, TenantId},
    transport::ResultEnvelope,
    workflow::WorkflowPlan,
};
use vroster::{config::RosterConfig, model::TargetInput, store::RosterStore};

#[derive(Parser)]
#[command(about = "Core target inventory and durable batch scheduler for Valle")]
struct Args {
    #[arg(
        long,
        env = "VROSTER_CONFIG_FILE",
        default_value = "crates/vroster/examples/config.json"
    )]
    config: PathBuf,
    #[arg(long, env = "DATABASE_URL", hide_env_values = true)]
    database_url: Option<String>,
    #[arg(long, env = "NATS_URL", hide_env_values = true)]
    nats_url: Option<String>,
    #[arg(long, env = "NATS_CREDENTIALS_FILE", hide_env_values = true)]
    nats_credentials_file: Option<String>,
    #[arg(long, env = "NATS_TOKEN_FILE", hide_env_values = true)]
    nats_token_file: Option<String>,
    #[arg(long, env = "VROSTER_ALLOW_INSECURE_LOCAL")]
    allow_insecure_local: bool,
    /// Permit unauthenticated NATS over development cluster networking.
    /// Explicit opt-in; never set this in a production environment.
    #[arg(long, env = "VROSTER_ALLOW_INSECURE_DEVELOPMENT")]
    allow_insecure_development: bool,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Validate the pinned route configuration without contacting dependencies.
    Check,
    /// Check the database and active result consumers without provisioning them.
    Health {
        #[arg(long)]
        plan: PathBuf,
    },
    /// Apply the PostgreSQL schema.
    Migrate,
    /// Explicit local provisioning; Serve never creates broker streams.
    InitStreams,
    /// Create or update one target from a JSON file.
    Upsert { file: PathBuf },
    /// Inspect target and outbox counts.
    Status,
    /// Claim and publish at most one batch per route.
    PollOnce,
    /// Preview the next worker envelopes from a stored result JSON file.
    PlanResult { plan: PathBuf, result: PathBuf },
    /// Persist one result and its next jobs, then relay them to JetStream.
    QueueResult { plan: PathBuf, result: PathBuf },
    /// Retry unpublished workflow jobs for one pinned deployment.
    RelayWorkflow { plan: PathBuf },
    /// Poll targets and optionally run workflow engine until SIGTERM or Ctrl-C.
    Serve {
        #[arg(long, env = "VROSTER_WORKFLOW_PLAN")]
        workflow_plan: Option<PathBuf>,
    },
    /// Run continuous workflow result consumption and relay for one pinned plan.
    ServeWorkflow {
        #[arg(long, env = "VROSTER_WORKFLOW_PLAN")]
        plan: PathBuf,
    },
    /// Retrieve committed outputs from the catalog by contract and scope.
    LookupOutputs {
        #[arg(long)]
        contract: String,
        #[arg(long)]
        tenant_id: Option<String>,
        #[arg(long, default_value_t = 10)]
        limit: u32,
    },
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "vroster=info".into()),
        )
        .init();
    let args = Args::parse();
    let config = load_config(&args.config).await?;
    match &args.command {
        Command::Check => println!("{}", serde_json::to_string_pretty(&config)?),
        Command::Health { plan } => {
            let plan = load_workflow_plan(plan).await?;
            open_store(&args).await?.ping().await?;
            let js = connect_nats(&args).await?;
            verify_workflow_streams(&js, &plan).await?;
            let subject = valle_core::workflow::source_commands_subject(
                &plan.deployment_id,
                &plan.routes[0].from_tram_id,
            );
            let stream = js.get_stream(js.stream_by_subject(&subject).await?).await?;
            let runners: std::collections::BTreeSet<_> = plan
                .routes
                .iter()
                .flat_map(|r| [&r.from_tram_id, &r.to_tram_id])
                .collect();
            for runner in runners {
                let name =
                    valle_core::workflow::workflow_consumer_name(&plan.deployment_id, runner);
                let info = stream.consumer_info(&name).await?;
                ensure!(
                    info.num_waiting > 0,
                    "workflow consumer `{name}` has no active pull request"
                );
            }
        }
        Command::Migrate => open_store(&args).await?.migrate().await?,
        Command::Upsert { file } => {
            ensure!(
                tokio::fs::metadata(file).await?.len() <= 8192,
                "target file too large"
            );
            let input: TargetInput = serde_json::from_slice(&tokio::fs::read(file).await?)?;
            let id = open_store(&args)
                .await?
                .upsert(&config.namespace, &config, &input)
                .await?;
            println!("{id}");
        }
        Command::Status => {
            let store = open_store(&args).await?;
            let mut status = store.status(&config.namespace).await?;
            status["workflow"] = store
                .workflow_status(&config.deployment_id.to_string())
                .await?;
            println!("{}", serde_json::to_string_pretty(&status)?);
        }
        Command::InitStreams => {
            let js = connect_nats(&args).await?;
            for (id, route) in &config.routes {
                let identity = format!("{}:{id}", config.namespace);
                let digest = blake3::hash(identity.as_bytes()).to_hex();
                js.get_or_create_stream(stream::Config {
                    name: format!("VROSTER_{}", &digest[..16]),
                    subjects: vec![route.subject.clone()],
                    storage: stream::StorageType::File,
                    discard: stream::DiscardPolicy::New,
                    ..Default::default()
                })
                .await?;
            }
            verify_streams(&js, &config).await?;
        }
        Command::PollOnce => {
            let store = open_store(&args).await?;
            let js = connect_nats(&args).await?;
            verify_streams(&js, &config).await?;
            tick(&store, &js, &config).await?;
            println!(
                "{}",
                serde_json::to_string_pretty(&store.status(&config.namespace).await?)?
            );
        }
        Command::PlanResult { plan, result } => {
            let plan = load_workflow_plan(plan).await?;
            let result = load_workflow_result(result).await?;
            let jobs = vroster::workflow::plan_result(&result, &plan)?;
            println!("{}", serde_json::to_string_pretty(&jobs)?);
        }
        Command::QueueResult { plan, result } => {
            let plan = load_workflow_plan(plan).await?;
            let result = load_workflow_result(result).await?;
            let store = open_store(&args).await?;
            let queued = store.record_workflow_result(&result, &plan).await?;
            let js = connect_nats(&args).await?;
            verify_workflow_streams(&js, &plan).await?;
            let published = store.relay_workflow(&plan, config.batch_size, &js).await?;
            println!(
                "{}",
                serde_json::json!({"queued":queued,"published":published})
            );
        }
        Command::RelayWorkflow { plan } => {
            let plan = load_workflow_plan(plan).await?;
            let js = connect_nats(&args).await?;
            verify_workflow_streams(&js, &plan).await?;
            let published = open_store(&args)
                .await?
                .relay_workflow(&plan, config.batch_size, &js)
                .await?;
            println!("{}", serde_json::json!({"published":published}));
        }
        Command::Serve { workflow_plan } => {
            let store = open_store(&args).await?;
            let js = connect_nats(&args).await?;
            verify_streams(&js, &config).await?;
            let plan = if let Some(path) = workflow_plan {
                Some(load_workflow_plan(path).await?)
            } else {
                None
            };
            serve(&store, &js, &config, plan.as_ref()).await?;
        }
        Command::ServeWorkflow { plan } => {
            let plan = load_workflow_plan(plan).await?;
            let store = open_store(&args).await?;
            let js = connect_nats(&args).await?;
            serve_workflow_only(&store, &js, &plan, config.batch_size).await?;
        }
        Command::LookupOutputs {
            contract,
            tenant_id,
            limit,
        } => {
            let store = open_store(&args).await?;
            let contract_id = ContractId::declared(contract)?;
            let scope = match tenant_id {
                Some(id) => DataScope::Private {
                    tenant: Arc::new(TenantContext::authenticated(
                        TenantId::authenticated(id)?,
                        "default",
                        1,
                    )?),
                },
                None => DataScope::Public,
            };
            let records = store.lookup_outputs(&contract_id, &scope, *limit).await?;
            println!("{}", serde_json::to_string_pretty(&records)?);
        }
    }
    Ok(())
}

async fn load_workflow_plan(path: &Path) -> Result<WorkflowPlan> {
    ensure!(
        tokio::fs::metadata(path).await?.len() <= 256 * 1024,
        "workflow plan file too large"
    );
    let plan: WorkflowPlan = serde_json::from_slice(&tokio::fs::read(path).await?)?;
    plan.validate()?;
    Ok(plan)
}

async fn load_workflow_result(path: &Path) -> Result<ResultEnvelope> {
    ensure!(
        tokio::fs::metadata(path).await?.len() <= 900_000,
        "result file too large"
    );
    Ok(serde_json::from_slice(&tokio::fs::read(path).await?)?)
}

async fn verify_workflow_streams(js: &jetstream::Context, plan: &WorkflowPlan) -> Result<()> {
    for route in &plan.routes {
        let name = js.stream_by_subject(&route.to_subject).await?;
        let stream = js.get_stream(name).await?;
        let cfg = &stream.cached_info().config;
        ensure!(
            cfg.storage == stream::StorageType::File,
            "workflow stream must be file-backed"
        );
        ensure!(
            cfg.retention == stream::RetentionPolicy::WorkQueue,
            "workflow stream must be a work queue"
        );
        ensure!(
            cfg.max_age.is_zero() && cfg.discard == stream::DiscardPolicy::New,
            "workflow stream must retain pending work without expiry or discard-old eviction"
        );
    }
    Ok(())
}

async fn load_config(path: &Path) -> Result<RosterConfig> {
    let config: RosterConfig =
        serde_json::from_slice(&tokio::fs::read(path).await?).context("parse roster config")?;
    config.validate()?;
    Ok(config)
}

async fn open_store(args: &Args) -> Result<RosterStore> {
    let url = args
        .database_url
        .as_deref()
        .context("DATABASE_URL is required")?;
    RosterStore::connect(url).await
}

async fn connect_nats(args: &Args) -> Result<jetstream::Context> {
    let url = args.nats_url.as_deref().context("NATS_URL is required")?;
    ensure!(
        args.nats_credentials_file.is_none() || args.nats_token_file.is_none(),
        "choose NATS_CREDENTIALS_FILE or NATS_TOKEN_FILE"
    );
    let mut options = async_nats::ConnectOptions::new().name("vroster");
    if let Some(path) = &args.nats_credentials_file {
        options = options
            .credentials_file(path)
            .await
            .context("load NATS credentials")?;
    } else if let Some(path) = &args.nats_token_file {
        let token = tokio::fs::read_to_string(path)
            .await
            .context("load NATS token file")?;
        ensure!(!token.trim().is_empty(), "NATS token file is empty");
        options = options.token(token.trim().to_owned());
    } else {
        ensure!(
            insecure_development_allowed(
                url,
                args.allow_insecure_local,
                args.allow_insecure_development
            ),
            "NATS credentials are required outside explicit development mode"
        );
    }
    if args.allow_insecure_development {
        tracing::warn!("INSECURE DEVELOPMENT MODE: unauthenticated cluster NATS is permitted");
    }
    let client = options
        .connect(url)
        .await
        .map_err(|_| anyhow::anyhow!("NATS connection failed"))?;
    let mut js = jetstream::new(client);
    js.set_timeout(Duration::from_secs(10));
    Ok(js)
}

async fn verify_streams(js: &jetstream::Context, config: &RosterConfig) -> Result<()> {
    for route in config.routes.values() {
        let name = js.stream_by_subject(&route.subject).await?;
        let stream = js.get_stream(name).await?;
        let cfg = &stream.cached_info().config;
        ensure!(
            cfg.storage == stream::StorageType::File,
            "route stream must be file-backed"
        );
        ensure!(
            cfg.max_age.is_zero() && cfg.discard == stream::DiscardPolicy::New,
            "route stream must retain pending jobs without expiry or discard-old eviction"
        );
        ensure!(
            cfg.retention != stream::RetentionPolicy::Interest,
            "interest retention can discard unconsumed jobs"
        );
    }
    Ok(())
}

async fn tick(store: &RosterStore, js: &jetstream::Context, config: &RosterConfig) -> Result<()> {
    for (route_id, route) in &config.routes {
        let claimed = store
            .claim_due(
                &config.namespace,
                config.deployment_id,
                route_id,
                &route.subject,
                config.batch_size,
            )
            .await?;
        let published = store
            .relay_batch(
                &config.namespace,
                route_id,
                &route.subject,
                config.batch_size,
                js,
            )
            .await?;
        if claimed > 0 || published > 0 {
            tracing::info!(route_id, claimed, published, "target batch tick");
        }
    }
    Ok(())
}

async fn serve(
    store: &RosterStore,
    js: &jetstream::Context,
    config: &RosterConfig,
    workflow_plan: Option<&WorkflowPlan>,
) -> Result<()> {
    store.ping().await?;
    let (shutdown_tx, shutdown_rx) = tokio::sync::watch::channel(false);
    let mut workflow_task = None;
    if let Some(plan) = workflow_plan {
        let store = store.clone();
        let js = js.clone();
        let plan = plan.clone();
        let rx = shutdown_rx.clone();
        let batch_size = config.batch_size;
        workflow_task = Some(tokio::spawn(async move {
            vroster::workflow::run_workflow_engine(store, js, plan, batch_size, rx).await
        }));
    }

    let mut ticker = tokio::time::interval(Duration::from_secs(config.poll_interval_seconds));
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let stop = shutdown();
    tokio::pin!(stop);
    loop {
        tokio::select! {
            result = &mut stop => {
                result?;
                shutdown_tx.send(true).ok();
                break;
            }
            _ = ticker.tick() => {
                if let Err(error) = tick(store, js, config).await {
                    tracing::warn!(%error, "target poll failed; retrying on next tick");
                }
            }
        }
    }
    if let Some(task) = workflow_task {
        task.await??;
    }
    Ok(())
}

async fn serve_workflow_only(
    store: &RosterStore,
    js: &jetstream::Context,
    plan: &WorkflowPlan,
    batch_size: u32,
) -> Result<()> {
    store.ping().await?;
    let (shutdown_tx, shutdown_rx) = tokio::sync::watch::channel(false);
    let stop = shutdown();
    tokio::pin!(stop);
    let engine = vroster::workflow::run_workflow_engine(
        store.clone(),
        js.clone(),
        plan.clone(),
        batch_size,
        shutdown_rx,
    );
    tokio::select! {
        result = &mut stop => {
            result?;
            shutdown_tx.send(true).ok();
        }
        res = engine => {
            res?;
        }
    }
    Ok(())
}

async fn shutdown() -> Result<()> {
    #[cfg(unix)]
    {
        let mut terminate =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
        tokio::select! { _ = terminate.recv() => {}, _ = tokio::signal::ctrl_c() => {} }
    }
    #[cfg(not(unix))]
    tokio::signal::ctrl_c().await?;
    Ok(())
}

fn insecure_development_allowed(url: &str, local: bool, cluster: bool) -> bool {
    cluster || (local && matches!(url, "nats://127.0.0.1:4222" | "nats://localhost:4222"))
}

#[cfg(test)]
mod deployment_tests {
    use super::*;

    #[test]
    fn cluster_networking_requires_a_separate_explicit_development_opt_in() {
        let url = "nats://nats.valle-dev.svc.cluster.local:4222";
        assert!(!insecure_development_allowed(url, false, false));
        assert!(!insecure_development_allowed(url, true, false));
        assert!(insecure_development_allowed(url, false, true));
        assert!(insecure_development_allowed(
            "nats://127.0.0.1:4222",
            true,
            false
        ));
        assert!(!insecure_development_allowed(
            "nats://127.0.0.1:4222",
            false,
            false
        ));
    }
}
