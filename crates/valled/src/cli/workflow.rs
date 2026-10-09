//! `valled workflow-plan --world-id W` — print the active deployment's pinned
//! workflow plan.
//!
//! Vroster must validate results against exactly the plan `valled schedule`
//! stamps into every job, or it will dead-letter them as unpinned. That plan
//! is derived from the active deployment row by the same
//! [`build_workflow_plan`] the scheduler calls; this command exposes it
//! read-only so an operator never hand-writes a lookalike. It does not run
//! migrations, take locks, or write anything.

use anyhow::Context as _;
use sqlx::postgres::PgPoolOptions;

use crate::{
    data::pgsql::postgres::PostgresRepository, service::workflow::build_workflow_plan,
};

use super::WorkflowPlanArgs;

pub async fn run(args: &WorkflowPlanArgs) -> anyhow::Result<()> {
    let pool = PgPoolOptions::new()
        .max_connections(1)
        .connect(&args.database_url)
        .await
        .context("could not connect to PostgreSQL")?;
    let repository = PostgresRepository::new(pool);
    let deployment = repository
        .resolve_active_deployment_plan(&args.world_id)
        .await?
        .with_context(|| format!("world `{}` has no active deployment", args.world_id))?;
    if let Some(expected) = args.deployment_id {
        anyhow::ensure!(
            deployment.deployment_id == expected,
            "world `{}` is active as deployment {}, not {expected}",
            args.world_id,
            deployment.deployment_id
        );
    }
    let plan = build_workflow_plan(&repository, &deployment)
        .await?
        .with_context(|| {
            format!(
                "active deployment {} of world `{}` declares no routes",
                deployment.deployment_id, args.world_id
            )
        })?;
    println!("{}", serde_json::to_string_pretty(&plan)?);
    Ok(())
}
