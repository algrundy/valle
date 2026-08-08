use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};

use async_trait::async_trait;
use proto::tenant::context::{ExecutionContext, TenantContext, TenantId};
use tweak::{
    AnalyticsEngine, EnrichmentInput, EnrichmentWork, FactBatchRef, PrivateStorageCapability,
    PrivateWork, PublicWork, SearchIndexer, StructuredDocumentRef, Target, TargetState, Tweak,
    TweakContext, WorkStateActor, WorkStateStore,
};

#[derive(Default)]
struct Analytics {
    public_calls: AtomicUsize,
    private_calls: AtomicUsize,
    fail: AtomicBool,
}

#[async_trait]
impl AnalyticsEngine for Analytics {
    async fn enrich_public(&self, work: PublicWork) -> anyhow::Result<()> {
        anyhow::ensure!(
            work.context().private_capability().is_none(),
            "private route reached public analytics"
        );
        self.public_calls.fetch_add(1, Ordering::SeqCst);
        if self.fail.load(Ordering::SeqCst) {
            anyhow::bail!("analytics failed")
        }
        Ok(())
    }
    async fn enrich_private(&self, work: PrivateWork) -> anyhow::Result<()> {
        anyhow::ensure!(
            work.capability()
                .clickhouse_database()
                .starts_with("tenant_"),
            "unscoped private database"
        );
        let execution_tenant = work
            .context()
            .execution()
            .scope
            .private_tenant()
            .ok_or_else(|| anyhow::anyhow!("private adapter received public execution"))?;
        anyhow::ensure!(
            execution_tenant == work.capability().tenant().as_ref(),
            "private adapter tenant mismatch"
        );
        self.private_calls.fetch_add(1, Ordering::SeqCst);
        if self.fail.load(Ordering::SeqCst) {
            anyhow::bail!("analytics failed")
        }
        Ok(())
    }
}

#[derive(Default)]
struct Search {
    public_calls: AtomicUsize,
    private_calls: AtomicUsize,
    fail: AtomicBool,
}

#[async_trait]
impl SearchIndexer for Search {
    async fn index_public(&self, work: PublicWork) -> anyhow::Result<()> {
        anyhow::ensure!(
            work.context().private_capability().is_none(),
            "private route reached public search"
        );
        self.public_calls.fetch_add(1, Ordering::SeqCst);
        if self.fail.load(Ordering::SeqCst) {
            anyhow::bail!("search failed")
        }
        Ok(())
    }
    async fn index_private(&self, work: PrivateWork) -> anyhow::Result<()> {
        anyhow::ensure!(
            work.capability().tantivy_index().starts_with("tenant-"),
            "shared private index"
        );
        anyhow::ensure!(
            work.capability().minio_bucket().starts_with("tenant-"),
            "shared private bucket"
        );
        self.private_calls.fetch_add(1, Ordering::SeqCst);
        if self.fail.load(Ordering::SeqCst) {
            anyhow::bail!("search failed")
        }
        Ok(())
    }
}

fn tenant(name: &str, cell: &str) -> anyhow::Result<Arc<TenantContext>> {
    Ok(Arc::new(TenantContext::from_authenticated_route(
        TenantId::from_authenticated_claim(name)?,
        cell,
        1,
    )?))
}

fn private_context(
    name: &str,
    cell: &str,
    execution_id: &str,
) -> anyhow::Result<Arc<TweakContext>> {
    let tenant = tenant(name, cell)?;
    let execution = Arc::new(ExecutionContext::private(
        execution_id,
        format!("trace-{execution_id}"),
        Arc::clone(&tenant),
    ));
    let capability = Arc::new(PrivateStorageCapability::from_authenticated_route(
        tenant,
        format!("tenant_{name}"),
        format!("secret/ch/{name}"),
        format!("tenant-{name}"),
        format!("tenant-{name}"),
        format!("secret/minio/{name}"),
    )?);
    Ok(Arc::new(TweakContext::private(execution, capability)?))
}

fn public_context(execution_id: &str) -> anyhow::Result<Arc<TweakContext>> {
    Ok(Arc::new(TweakContext::public(Arc::new(
        ExecutionContext::public(execution_id, format!("trace-{execution_id}")),
    ))?))
}

fn facts(context: Arc<TweakContext>, work_id: &str) -> Arc<EnrichmentWork> {
    Arc::new(EnrichmentWork {
        work_id: work_id.into(),
        context,
        input: EnrichmentInput::Facts {
            facts: FactBatchRef {
                fact_batch_id: "batch-1".into(),
                predicate_revision: 1,
            },
        },
        plan_revision: 1,
    })
}

fn document(context: Arc<TweakContext>) -> Arc<EnrichmentWork> {
    Arc::new(EnrichmentWork {
        work_id: "document-1".into(),
        context,
        input: EnrichmentInput::Document {
            document: StructuredDocumentRef {
                document_id: "document-1".into(),
                extraction_revision: 1,
                bucket: "public-structured".into(),
                object_key: "documents/1.parquet".into(),
            },
        },
        plan_revision: 1,
    })
}

#[tokio::test]
async fn documents_skip_analytics_and_become_searchable() -> anyhow::Result<()> {
    let tweak = Tweak::new(
        WorkStateActor::spawn(),
        Analytics::default(),
        Search::default(),
    );
    let report = tweak.process(document(public_context("exec-doc")?)).await?;
    assert_eq!(report.progress.analytics, TargetState::Complete);
    assert_eq!(report.progress.search, TargetState::Complete);
    assert!(report.progress.is_complete());
    Ok(())
}

#[tokio::test]
async fn private_work_uses_private_adapters_with_shared_context() -> anyhow::Result<()> {
    let tweak = Tweak::new(
        WorkStateActor::spawn(),
        Analytics::default(),
        Search::default(),
    );
    let report = tweak
        .process(facts(
            private_context("acme", "cell-a", "exec-private")?,
            "facts-1",
        ))
        .await?;
    assert!(report.progress.is_complete());
    assert_eq!(report.progress.execution_id, "exec-private");
    Ok(())
}

#[tokio::test]
async fn mismatched_execution_and_capability_tenants_are_rejected() -> anyhow::Result<()> {
    let acme = tenant("acme", "cell-a")?;
    let other = tenant("other", "cell-a")?;
    let execution = Arc::new(ExecutionContext::private("exec-1", "trace-1", acme));
    let capability = Arc::new(PrivateStorageCapability::from_authenticated_route(
        other,
        "tenant_other",
        "secret/ch/other",
        "tenant-other",
        "tenant-other",
        "secret/minio/other",
    )?);
    assert!(TweakContext::private(execution, capability).is_err());
    Ok(())
}

#[tokio::test]
async fn public_execution_cannot_receive_private_capability() -> anyhow::Result<()> {
    let tenant = tenant("acme", "cell-a")?;
    let capability = Arc::new(PrivateStorageCapability::from_authenticated_route(
        tenant,
        "tenant_acme",
        "secret/ch/acme",
        "tenant-acme",
        "tenant-acme",
        "secret/minio/acme",
    )?);
    let execution = Arc::new(ExecutionContext::public("exec-1", "trace-1"));
    assert!(TweakContext::private(execution, capability).is_err());
    Ok(())
}

#[tokio::test]
async fn same_work_id_is_isolated_between_tenants() -> anyhow::Result<()> {
    let state = WorkStateActor::spawn();
    let acme_context = private_context("acme", "cell-a", "exec-acme")?;
    let beta_context = private_context("beta", "cell-b", "exec-beta")?;
    state
        .register(facts(Arc::clone(&acme_context), "same-id"))
        .await?;
    state
        .register(facts(Arc::clone(&beta_context), "same-id"))
        .await?;
    state
        .complete(Arc::clone(&acme_context), "same-id", Target::Analytics)
        .await?;
    let acme = state
        .progress(acme_context, "same-id")
        .await?
        .ok_or_else(|| anyhow::anyhow!("missing acme progress"))?;
    let beta = state
        .progress(beta_context, "same-id")
        .await?
        .ok_or_else(|| anyhow::anyhow!("missing beta progress"))?;
    assert_eq!(acme.analytics, TargetState::Complete);
    assert_eq!(beta.analytics, TargetState::Pending);
    assert_eq!(beta.execution_id, "exec-beta");
    Ok(())
}

#[tokio::test]
async fn search_failure_does_not_undo_completed_analytics() -> anyhow::Result<()> {
    let search = Search::default();
    search.fail.store(true, Ordering::SeqCst);
    let tweak = Tweak::new(WorkStateActor::spawn(), Analytics::default(), search);
    let report = tweak
        .process(facts(public_context("exec-failure")?, "facts-failure"))
        .await?;
    assert_eq!(report.progress.analytics, TargetState::Complete);
    assert_eq!(report.progress.search, TargetState::Failed);
    assert!(report.search_error.is_some());
    Ok(())
}

#[tokio::test]
async fn retry_skips_completed_targets() -> anyhow::Result<()> {
    let context = public_context("exec-retry")?;
    let work = facts(context, "facts-retry");
    let tweak = Tweak::new(
        WorkStateActor::spawn(),
        Analytics::default(),
        Search::default(),
    );
    assert!(
        tweak
            .process(Arc::clone(&work))
            .await?
            .progress
            .is_complete()
    );
    assert!(tweak.process(work).await?.progress.is_complete());
    Ok(())
}

#[tokio::test]
async fn invalid_private_capability_is_rejected() -> anyhow::Result<()> {
    let result = PrivateStorageCapability::from_authenticated_route(
        tenant("acme", "cell-a")?,
        "",
        "secret",
        "tenant-acme",
        "tenant-acme",
        "secret",
    );
    assert!(result.is_err());
    Ok(())
}

#[tokio::test]
async fn actor_shutdown_returns_error_without_panicking() -> anyhow::Result<()> {
    let state = WorkStateActor::spawn();
    let context = public_context("exec-shutdown")?;
    state.shutdown().await?;
    let result = state.progress(context, "missing").await;
    assert!(result.is_err());
    Ok(())
}
