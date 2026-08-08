mod common;

use std::sync::Arc;

use chrono::{Duration, Utc};
use craft::{
    CandidateCatalog, CandidateCatalogActor, Coordinator, FinalizationActor, FinalizationStore,
    ProcessOutcome,
};

use common::{Engine, candidate, job, plans, private_context};

#[tokio::test]
async fn candidate_actor_shutdown_returns_error_without_panicking() -> anyhow::Result<()> {
    let actor = CandidateCatalogActor::spawn();
    actor.shutdown().await?;
    let context = private_context("acme")?;
    assert!(actor.get(context.as_ref(), "missing").await.is_err());
    Ok(())
}

#[tokio::test]
async fn finalization_actor_shutdown_returns_error_without_panicking() -> anyhow::Result<()> {
    let actor = FinalizationActor::spawn();
    actor.shutdown().await?;
    let context = private_context("acme")?;
    assert!(actor.commit(context.as_ref(), "missing").await.is_err());
    Ok(())
}

#[tokio::test]
async fn replay_returns_existing_commit_without_duplicate_execution() -> anyhow::Result<()> {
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
    let request = job(context);
    assert!(matches!(
        craft.process(request.clone()).await?,
        ProcessOutcome::Committed(_)
    ));
    assert!(matches!(
        craft.process(request).await?,
        ProcessOutcome::PreviouslyCommitted(_)
    ));
    Ok(())
}

#[tokio::test]
async fn finalization_lookup_is_context_bound() -> anyhow::Result<()> {
    let actor = FinalizationActor::spawn();
    let context = private_context("acme")?;
    assert!(actor.commit(context.as_ref(), "missing").await?.is_none());
    assert!(actor.due(Utc::now()).await?.is_empty());
    Ok(())
}
