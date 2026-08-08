use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};

use async_trait::async_trait;
use chrono::{Duration, Utc};
use craft::{
    CandidateCatalog, CandidateCatalogActor, CandidateObject, CandidateObjectStore, CandidateSet,
    Coordinator, DerivationEngine, DerivationJob, DerivationPlan, DerivationScope,
    ExecutionReceipt, FinalizationActor, PlanProvider, PrivateDerivationRequest,
    PrivateStorageCapability, ProcessOutcome, PublicDerivationRequest, TenantId,
};

struct Plans(BTreeMap<(String, u32), Arc<DerivationPlan>>);
#[async_trait]
impl PlanProvider for Plans {
    async fn get(&self, id: &str, revision: u32) -> anyhow::Result<Arc<DerivationPlan>> {
        self.0
            .get(&(id.to_owned(), revision))
            .cloned()
            .ok_or_else(|| anyhow::anyhow!("plan missing"))
    }
}

#[derive(Default)]
struct Engine {
    public: AtomicUsize,
    private: AtomicUsize,
}
#[async_trait]
impl DerivationEngine for Engine {
    async fn execute_public(
        &self,
        request: PublicDerivationRequest,
    ) -> anyhow::Result<ExecutionReceipt> {
        self.public.fetch_add(1, Ordering::SeqCst);
        Ok(ExecutionReceipt {
            run_id: request.run_id().into(),
            facts_written: 20,
        })
    }
    async fn execute_private(
        &self,
        request: PrivateDerivationRequest,
    ) -> anyhow::Result<ExecutionReceipt> {
        anyhow::ensure!(
            request
                .capability()
                .clickhouse_database()
                .starts_with("tenant_"),
            "unscoped database"
        );
        self.private.fetch_add(1, Ordering::SeqCst);
        Ok(ExecutionReceipt {
            run_id: request.run_id().into(),
            facts_written: 10,
        })
    }
}

#[derive(Default)]
struct Objects {
    public: AtomicUsize,
    private: AtomicUsize,
}
#[async_trait]
impl CandidateObjectStore for Objects {
    async fn delete_public(&self, objects: Arc<[CandidateObject]>) -> anyhow::Result<()> {
        self.public.fetch_add(objects.len(), Ordering::SeqCst);
        Ok(())
    }
    async fn delete_private(
        &self,
        capability: Arc<PrivateStorageCapability>,
        objects: Arc<[CandidateObject]>,
    ) -> anyhow::Result<()> {
        anyhow::ensure!(
            objects
                .iter()
                .all(|object| object.bucket == capability.candidate_bucket()),
            "cross-bucket deletion"
        );
        self.private.fetch_add(objects.len(), Ordering::SeqCst);
        Ok(())
    }
}

fn capability(tenant: &str) -> anyhow::Result<Arc<PrivateStorageCapability>> {
    Ok(Arc::new(
        PrivateStorageCapability::from_authenticated_route(
            TenantId::from_authenticated_claim(tenant)?,
            "cell-a",
            format!("tenant_{tenant}"),
            format!("secret/ch/{tenant}"),
            format!("candidate-{tenant}"),
            format!("secret/minio/{tenant}"),
            1,
        )?,
    ))
}

fn plans() -> Plans {
    let plan = Arc::new(DerivationPlan {
        plan_id: "sec.measurements".into(),
        revision: 1,
        predicate_id: "virgil.reported".into(),
        predicate_revision: 1,
        required_sources: BTreeSet::from(["sec.num".into()]),
        operation: "sec_v1".into(),
    });
    Plans(BTreeMap::from([((plan.plan_id.clone(), 1), plan)]))
}

fn set(id: &str, scope: DerivationScope) -> Arc<CandidateSet> {
    let bucket = match &scope {
        DerivationScope::Public => "public-candidates".into(),
        DerivationScope::Private { capability } => capability.candidate_bucket().into(),
    };
    Arc::new(CandidateSet {
        candidate_set_id: id.into(),
        ingestion_id: "ingest".into(),
        source_type: "sec.num".into(),
        schema_id: "sec.num".into(),
        schema_revision: 1,
        scope,
        objects: Arc::from([CandidateObject {
            bucket,
            object_key: format!("{id}.parquet"),
            checksum_blake3: "abc".into(),
            rows: 100,
            bytes: 4096,
        }]),
        sealed_at: Utc::now(),
    })
}

fn job(scope: DerivationScope) -> DerivationJob {
    DerivationJob {
        job_id: "job".into(),
        plan_id: "sec.measurements".into(),
        plan_revision: 1,
        scope,
        candidate_set_ids: Arc::from(["num".into()]),
    }
}

async fn coordinator(
    scope: DerivationScope,
    retention: Duration,
) -> anyhow::Result<Coordinator<CandidateCatalogActor, FinalizationActor, Plans, Engine>> {
    let catalog = CandidateCatalogActor::spawn();
    catalog.put(set("num", scope)).await?;
    Ok(Coordinator::new(
        catalog,
        FinalizationActor::spawn(),
        plans(),
        Engine::default(),
        retention,
    ))
}

#[tokio::test]
async fn private_job_uses_private_engine_and_preserves_capability() -> anyhow::Result<()> {
    let scope = DerivationScope::Private {
        capability: capability("acme")?,
    };
    let craft = coordinator(scope.clone(), Duration::days(7)).await?;
    let ProcessOutcome::Committed(commit) = craft.process(job(scope)).await? else {
        anyhow::bail!("expected commit")
    };
    let DerivationScope::Private { capability } = &commit.scope else {
        anyhow::bail!("lost private route")
    };
    assert_eq!(capability.tenant_id().as_str(), "acme");
    Ok(())
}

#[tokio::test]
async fn wrong_tenant_cannot_resolve_candidate_id() -> anyhow::Result<()> {
    let acme = DerivationScope::Private {
        capability: capability("acme")?,
    };
    let other = DerivationScope::Private {
        capability: capability("other")?,
    };
    let catalog = CandidateCatalogActor::spawn();
    catalog.put(set("same-id", acme.clone())).await?;
    assert!(catalog.get(&acme, "same-id").await?.is_some());
    assert!(catalog.get(&other, "same-id").await?.is_none());
    assert!(
        catalog
            .get(&DerivationScope::Public, "same-id")
            .await?
            .is_none()
    );
    Ok(())
}

#[tokio::test]
async fn same_candidate_id_can_exist_in_multiple_tenant_scopes() -> anyhow::Result<()> {
    let acme = DerivationScope::Private {
        capability: capability("acme")?,
    };
    let other = DerivationScope::Private {
        capability: capability("other")?,
    };
    let catalog = CandidateCatalogActor::spawn();
    catalog.put(set("same-id", acme.clone())).await?;
    catalog.put(set("same-id", other.clone())).await?;
    assert!(catalog.get(&acme, "same-id").await?.is_some());
    assert!(catalog.get(&other, "same-id").await?.is_some());
    Ok(())
}

#[tokio::test]
async fn private_manifest_cannot_reference_another_bucket() -> anyhow::Result<()> {
    let scope = DerivationScope::Private {
        capability: capability("acme")?,
    };
    let mut candidate = set("num", scope);
    let value = Arc::make_mut(&mut candidate);
    value.objects = Arc::from([CandidateObject {
        bucket: "candidate-other".into(),
        object_key: "bad.parquet".into(),
        checksum_blake3: "abc".into(),
        rows: 1,
        bytes: 1,
    }]);
    assert!(value.validate().is_err());
    Ok(())
}

#[tokio::test]
async fn public_and_private_cleanup_use_different_methods() -> anyhow::Result<()> {
    let private_scope = DerivationScope::Private {
        capability: capability("acme")?,
    };
    let private = coordinator(private_scope.clone(), Duration::seconds(-1)).await?;
    private.process(job(private_scope)).await?;
    let objects = Objects::default();
    assert_eq!(private.expire_due(&objects).await?, 1);
    assert_eq!(objects.private.load(Ordering::SeqCst), 1);
    assert_eq!(objects.public.load(Ordering::SeqCst), 0);
    Ok(())
}

#[tokio::test]
async fn public_job_remains_supported_without_private_capability() -> anyhow::Result<()> {
    let craft = coordinator(DerivationScope::Public, Duration::days(7)).await?;
    let ProcessOutcome::Committed(commit) = craft.process(job(DerivationScope::Public)).await?
    else {
        anyhow::bail!("expected commit")
    };
    assert_eq!(commit.scope, DerivationScope::Public);
    Ok(())
}
