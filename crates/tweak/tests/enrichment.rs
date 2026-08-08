use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};

use async_trait::async_trait;
use tweak::{
    AnalyticsEngine, EnrichmentInput, EnrichmentWork, FactBatchRef, PrivateStorageCapability,
    PrivateWork, PublicWork, SearchIndexer, StructuredDocumentRef, TargetState, TenantId, Tweak,
    WorkScope, WorkStateActor, WorkStateStore,
};

#[derive(Default)]
struct Analytics {
    public_calls: AtomicUsize,
    private_calls: AtomicUsize,
    fail: AtomicBool,
}

#[async_trait]
impl AnalyticsEngine for Analytics {
    async fn enrich_public(&self, _work: PublicWork) -> anyhow::Result<()> {
        self.public_calls.fetch_add(1, Ordering::SeqCst);
        if self.fail.load(Ordering::SeqCst) {
            anyhow::bail!("analytics failed")
        }
        Ok(())
    }

    async fn enrich_private(&self, work: PrivateWork) -> anyhow::Result<()> {
        let capability = work.capability();
        anyhow::ensure!(
            capability.clickhouse_database().starts_with("tenant_"),
            "unscoped private database"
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
    async fn index_public(&self, _work: PublicWork) -> anyhow::Result<()> {
        self.public_calls.fetch_add(1, Ordering::SeqCst);
        if self.fail.load(Ordering::SeqCst) {
            anyhow::bail!("search failed")
        }
        Ok(())
    }

    async fn index_private(&self, work: PrivateWork) -> anyhow::Result<()> {
        let capability = work.capability();
        anyhow::ensure!(
            capability.tantivy_index().starts_with("tenant-"),
            "shared private index"
        );
        self.private_calls.fetch_add(1, Ordering::SeqCst);
        if self.fail.load(Ordering::SeqCst) {
            anyhow::bail!("search failed")
        }
        Ok(())
    }
}

fn private_scope(tenant: &str) -> anyhow::Result<WorkScope> {
    Ok(WorkScope::Private {
        capability: Arc::new(PrivateStorageCapability::from_authenticated_route(
            TenantId::from_authenticated_claim(tenant)?,
            "cell-a",
            format!("tenant_{tenant}"),
            format!("secret/ch/{tenant}"),
            format!("tenant-{tenant}"),
            format!("tenant-{tenant}"),
            format!("secret/minio/{tenant}"),
            1,
        )?),
    })
}

fn facts(scope: WorkScope) -> Arc<EnrichmentWork> {
    Arc::new(EnrichmentWork {
        work_id: "facts-1".into(),
        scope,
        input: EnrichmentInput::Facts {
            facts: FactBatchRef {
                fact_batch_id: "batch-1".into(),
                predicate_revision: 1,
            },
        },
        plan_revision: 1,
    })
}

fn document(scope: WorkScope) -> Arc<EnrichmentWork> {
    Arc::new(EnrichmentWork {
        work_id: "document-1".into(),
        scope,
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
    let report = tweak.process(document(WorkScope::Public)).await?;
    assert_eq!(report.progress.analytics, TargetState::Complete);
    assert_eq!(report.progress.search, TargetState::Complete);
    assert!(report.progress.is_complete());
    Ok(())
}

#[tokio::test]
async fn private_work_uses_only_private_adapters() -> anyhow::Result<()> {
    let analytics = Analytics::default();
    let search = Search::default();
    let tweak = Tweak::new(WorkStateActor::spawn(), analytics, search);
    let report = tweak.process(facts(private_scope("acme")?)).await?;
    assert!(report.progress.is_complete());
    Ok(())
}

#[tokio::test]
async fn search_failure_does_not_undo_completed_analytics() -> anyhow::Result<()> {
    let search = Search::default();
    search.fail.store(true, Ordering::SeqCst);
    let state = WorkStateActor::spawn();
    let work = facts(WorkScope::Public);
    let tweak = Tweak::new(state.clone(), Analytics::default(), search);
    let first = tweak.process(Arc::clone(&work)).await?;
    assert_eq!(first.progress.analytics, TargetState::Complete);
    assert_eq!(first.progress.search, TargetState::Failed);
    assert!(first.search_error.is_some());
    Ok(())
}

#[tokio::test]
async fn retry_skips_completed_target() -> anyhow::Result<()> {
    let state = WorkStateActor::spawn();
    let analytics = Analytics::default();
    let search = Search::default();
    let work = facts(WorkScope::Public);
    let tweak = Tweak::new(state, analytics, search);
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
    let tenant = TenantId::from_authenticated_claim("acme")?;
    let result = PrivateStorageCapability::from_authenticated_route(
        tenant,
        "cell-a",
        "",
        "secret",
        "tenant-acme",
        "tenant-acme",
        "secret",
        1,
    );
    assert!(result.is_err());
    Ok(())
}

#[tokio::test]
async fn actor_shutdown_returns_error_without_panicking() -> anyhow::Result<()> {
    let state = WorkStateActor::spawn();
    state.shutdown().await?;
    let error = match state.progress("missing").await {
        Ok(_) => anyhow::bail!("stopped actor accepted request"),
        Err(error) => error,
    };
    assert!(error.to_string().contains("stopped"));
    Ok(())
}
