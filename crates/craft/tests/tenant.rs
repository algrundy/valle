mod common;

use std::sync::Arc;

use chrono::Duration;
use craft::{
    CandidateCatalog, CandidateCatalogActor, Coordinator, CraftContext, FinalizationActor,
    PrivateStorageCapability, ProcessOutcome,
};
use proto::tenant::context::ExecutionContext;

use common::{Engine, candidate, job, plans, private_context, public_context, tenant};

#[test]
fn private_context_requires_matching_proto_tenant() -> anyhow::Result<()> {
    let acme = tenant("acme", "cell-a", 1)?;
    let other = tenant("other", "cell-a", 1)?;
    let execution = Arc::new(ExecutionContext::private("execution", "trace", acme));
    let capability = Arc::new(PrivateStorageCapability::from_authenticated_route(
        other,
        "tenant_other",
        "secret/ch/other",
        "candidate-other",
        "secret/minio/other",
    )?);
    assert!(CraftContext::private(execution, capability).is_err());
    Ok(())
}

#[test]
fn private_context_rejects_public_execution_context() -> anyhow::Result<()> {
    let capability = private_context("acme")?
        .private_capability()
        .cloned()
        .ok_or_else(|| anyhow::anyhow!("test capability missing"))?;
    let execution = Arc::new(ExecutionContext::public("execution", "trace"));
    assert!(CraftContext::private(execution, capability).is_err());
    Ok(())
}

#[tokio::test]
async fn private_derivation_preserves_proto_context_through_commit() -> anyhow::Result<()> {
    let context = private_context("acme")?;
    let catalog = CandidateCatalogActor::spawn();
    catalog.put(candidate("num", Arc::clone(&context))).await?;
    let craft = Coordinator::new(
        catalog,
        FinalizationActor::spawn(),
        plans(),
        Engine::default(),
        Duration::days(7),
    );
    let ProcessOutcome::Committed(commit) = craft.process(job(context)).await? else {
        anyhow::bail!("expected commit")
    };
    let tenant = commit
        .context
        .tenant()
        .ok_or_else(|| anyhow::anyhow!("tenant lost"))?;
    assert_eq!(tenant.tenant_id().as_str(), "acme");
    assert_eq!(tenant.cell_id(), "cell-a");
    assert_eq!(tenant.authorization_revision(), 1);
    Ok(())
}

#[tokio::test]
async fn public_derivation_uses_proto_public_context() -> anyhow::Result<()> {
    let context = public_context()?;
    let catalog = CandidateCatalogActor::spawn();
    catalog.put(candidate("num", Arc::clone(&context))).await?;
    let craft = Coordinator::new(
        catalog,
        FinalizationActor::spawn(),
        plans(),
        Engine::default(),
        Duration::days(7),
    );
    let ProcessOutcome::Committed(commit) = craft.process(job(context)).await? else {
        anyhow::bail!("expected commit")
    };
    assert!(commit.context.is_public());
    Ok(())
}
