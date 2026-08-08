#![allow(dead_code)]

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};

use async_trait::async_trait;
use chrono::Utc;
use craft::{
    CandidateSet, CraftContext, DerivationEngine, DerivationJob, DerivationPlan,
    ExecutionReceipt, PlanProvider, PrivateDerivationRequest, PrivateStorageCapability,
    PublicDerivationRequest,
};
use proto::tenant::{cand_context::CandidateConext, cand_po::CandidatePartitionObject, context::{ExecutionContext, TenantContext, TenantId}};

pub struct Plans(pub BTreeMap<(String, u32), Arc<DerivationPlan>>);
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
pub struct Engine {
    pub public: AtomicUsize,
    pub private: AtomicUsize,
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

pub fn tenant(id: &str, cell: &str, revision: u64) -> anyhow::Result<Arc<TenantContext>> {
    Ok(Arc::new(TenantContext::from_authenticated_route(
        TenantId::from_authenticated_claim(id)?,
        cell,
        revision,
    )?))
}

pub fn private_context(id: &str) -> anyhow::Result<Arc<CraftContext>> {
    let tenant = tenant(id, "cell-a", 1)?;
    let execution = Arc::new(ExecutionContext::private(
        "execution",
        "trace",
        Arc::clone(&tenant),
    ));
    let capability = Arc::new(PrivateStorageCapability::from_authenticated_route(
        tenant,
        format!("tenant_{id}"),
        format!("secret/ch/{id}"),
        format!("candidate-{id}"),
        format!("secret/minio/{id}"),
    )?);
    Ok(Arc::new(CraftContext::private(execution, capability)?))
}

pub fn public_context() -> anyhow::Result<Arc<CraftContext>> {
    Ok(Arc::new(CraftContext::public(Arc::new(
        ExecutionContext::public("execution", "trace"),
    ))?))
}

pub fn candidate(id: &str, context: Arc<CraftContext>) -> Arc<CandidateSet> {
    let bucket = context.private_capability().map_or_else(
        || "public-candidates".to_owned(),
        |cap| cap.candidate_bucket().to_owned(),
    );
    let candidate_context = CandidateConext{
        candidate_set_id: id.into(),
        ingestion_id: "ingestion".into(),
        source_type: "sec.num".into(),
        schema_id: "sec.num".into(),
        schema_revision: 1,
    };
    Arc::new(CandidateSet {
        candidate_context,
        context,
        objects: Arc::from([CandidatePartitionObject {
            bucket,
            object_key: format!("{id}.parquet"),
            checksum_blake3: "abc".into(),
            rows: 100,
            bytes: 4096,
        }]),
        sealed_at: Utc::now(),
    })
}

pub fn plans() -> Plans {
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

pub fn job(context: Arc<CraftContext>) -> DerivationJob {
    DerivationJob {
        job_id: "job".into(),
        plan_id: "sec.measurements".into(),
        plan_revision: 1,
        context,
        candidate_set_ids: Arc::from(["num".into()]),
    }
}
