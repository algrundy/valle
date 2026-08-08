use std::sync::Arc;

use chrono::{Duration, Utc};

use crate::{
    CandidateCatalog, CandidateObjectStore, CandidateSet, DerivationEngine, DerivationJob,
    DerivationScope, FactBatchCommit, FinalizationStore, PlanProvider, PrivateDerivationRequest,
    ProcessOutcome::PreviouslyCommitted, PublicDerivationRequest, TweakWorkItem, stable_id,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProcessOutcome {
    Committed(Arc<FactBatchCommit>),
    PreviouslyCommitted(Arc<FactBatchCommit>),
}

pub struct Coordinator<C, F, P, E> {
    candidates: C,
    finalization: F,
    plans: P,
    engine: E,
    retention: Duration,
}

impl<C, F, P, E> Coordinator<C, F, P, E>
where
    C: CandidateCatalog,
    F: FinalizationStore,
    P: PlanProvider,
    E: DerivationEngine,
{
    pub fn new(candidates: C, finalization: F, plans: P, engine: E, retention: Duration) -> Self {
        Self {
            candidates,
            finalization,
            plans,
            engine,
            retention,
        }
    }

    pub async fn process(&self, job: DerivationJob) -> anyhow::Result<ProcessOutcome> {
        anyhow::ensure!(
            !job.candidate_set_ids.is_empty(),
            "job has no candidate sets"
        );
        let run_id = job.run_id();
        if let Some(commit) = self.finalization.commit(&job.scope, &run_id).await? {
            return Ok(PreviouslyCommitted(commit));
        }
        let sets = self
            .load_candidates(&job.scope, &job.candidate_set_ids)
            .await?;
        let plan = self.plans.get(&job.plan_id, job.plan_revision).await?;
        validate_sources(&sets, &plan.required_sources)?;
        let input_rows = sets.iter().map(|set| set.total_rows()).sum();
        let candidates: Arc<[Arc<CandidateSet>]> = Arc::from(sets);
        let receipt = match &job.scope {
            DerivationScope::Public => {
                self.engine
                    .execute_public(PublicDerivationRequest {
                        run_id: run_id.clone(),
                        plan: Arc::clone(&plan),
                        candidates,
                    })
                    .await?
            }
            DerivationScope::Private { capability } => {
                self.engine
                    .execute_private(PrivateDerivationRequest {
                        run_id: run_id.clone(),
                        capability: Arc::clone(capability),
                        plan: Arc::clone(&plan),
                        candidates,
                    })
                    .await?
            }
        };
        anyhow::ensure!(receipt.run_id == run_id, "engine returned a foreign run id");

        let committed_at = Utc::now();
        let commit = Arc::new(FactBatchCommit {
            run_id: run_id.clone(),
            job_id: job.job_id,
            plan_id: plan.plan_id.clone(),
            plan_revision: plan.revision,
            predicate_id: plan.predicate_id.clone(),
            predicate_revision: plan.predicate_revision,
            candidate_set_ids: Arc::clone(&job.candidate_set_ids),
            scope: job.scope,
            input_rows,
            facts_written: receipt.facts_written,
            committed_at,
        });
        let tweak = TweakWorkItem {
            event_id: stable_id("tweak-work", &run_id),
            event_type: "virgil.fact_batch_committed.v1".into(),
            run_id,
            fact_batch: Arc::clone(&commit),
            created_at: committed_at,
        };
        self.finalization
            .finalize(Arc::clone(&commit), tweak, committed_at + self.retention)
            .await?;
        Ok(ProcessOutcome::Committed(commit))
    }

    async fn load_candidates(
        &self,
        scope: &DerivationScope,
        ids: &[String],
    ) -> anyhow::Result<Vec<Arc<CandidateSet>>> {
        let mut sets = Vec::with_capacity(ids.len());
        for id in ids {
            let set = self.candidates.get(scope, id).await?.ok_or_else(|| {
                anyhow::anyhow!("candidate set is absent from the authorized scope: {id}")
            })?;
            set.validate()?;
            sets.push(set);
        }
        Ok(sets)
    }

    pub async fn expire_due<O: CandidateObjectStore>(&self, objects: &O) -> anyhow::Result<usize> {
        let due = self.finalization.due(Utc::now()).await?;
        let mut expired = 0;
        for work in due {
            let set = self
                .candidates
                .get(&work.scope, &work.candidate_set_id)
                .await?
                .ok_or_else(|| {
                    anyhow::anyhow!("authorized candidate manifest missing during expiration")
                })?;
            match &work.scope {
                DerivationScope::Public => objects.delete_public(Arc::clone(&set.objects)).await?,
                DerivationScope::Private { capability } => {
                    objects
                        .delete_private(Arc::clone(capability), Arc::clone(&set.objects))
                        .await?
                }
            }
            self.finalization
                .mark_expired(&work.scope, &work.candidate_set_id)
                .await?;
            expired += 1;
        }
        Ok(expired)
    }
}

fn validate_sources(
    sets: &[Arc<CandidateSet>],
    required: &std::collections::BTreeSet<String>,
) -> anyhow::Result<()> {
    let actual: std::collections::BTreeSet<_> =
        sets.iter().map(|set| set.source_type.as_str()).collect();
    let missing: Vec<_> = required
        .iter()
        .filter(|source| !actual.contains(source.as_str()))
        .cloned()
        .collect();
    anyhow::ensure!(
        missing.is_empty(),
        "required candidate sources are missing: {missing:?}"
    );
    Ok(())
}
