use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use uuid::Uuid;

use crate::{
    data::pgsql::{
        postgres::PostgresRepository,
        queries::{
            insert::{INSERT_COMPOSITION_SUBMISSION, INSERT_SUBMISSION},
            select::{
                SELECT_COMPOSITION_SOURCE_BY_DEPLOYMENT, SELECT_COMPOSITION_SOURCE_BY_SUBMISSION,
                SELECT_LATEST_COMPOSITION_SOURCE, SELECT_SUBMISSION_BY_IDEMPOTENCY_KEY,
                SELECT_SUBMISSION_DEPLOYMENTS, SELECT_SUBMISSION_RUNNERS, SELECT_SUBMISSION_STATUS,
            },
            update::{CLAIM_SUBMISSIONS, COMPLETE_SUBMISSION, REJECT_SUBMISSION},
        },
    },
    proto::{
        domain::{
            CompositionSource, NewSubmission, RunningDeploymentStatus, SubmissionDeploymentStatus,
            SubmissionOutcome, SubmissionReceipt, SubmissionRunnerStatus, SubmissionStatus,
            ValangSubmission,
        },
        error::ControlPlaneError,
    },
};

#[derive(sqlx::FromRow)]
struct ReceiptRow {
    id: Uuid,
    status: String,
    source_digest: String,
}

#[derive(sqlx::FromRow)]
struct ExistingSubmissionRow {
    id: Uuid,
    status: String,
    source_digest: String,
    profile: String,
    author_plane: String,
    tenant_id: Option<String>,
}

#[derive(sqlx::FromRow)]
struct SubmissionStatusRow {
    id: Uuid,
    status: String,
    profile: String,
    author_plane: String,
    tenant_id: Option<String>,
    submitted_by: String,
    source_digest: String,
    manifest_digest: Option<String>,
    diagnostics: Option<serde_json::Value>,
    created_at: DateTime<Utc>,
    claimed_at: Option<DateTime<Utc>>,
    completed_at: Option<DateTime<Utc>>,
}

#[derive(sqlx::FromRow)]
struct DeploymentRow {
    id: Uuid,
    system_id: String,
    revision: i64,
    rollback_of: Option<Uuid>,
    status: String,
    created_at: DateTime<Utc>,
}

#[derive(sqlx::FromRow)]
struct RunnerRow {
    deployment_id: Uuid,
    worker_id: String,
    worker_kind: String,
    plan_bucket: Option<String>,
    plan_key: Option<String>,
    plan_digest: Option<String>,
    status: String,
    last_error: Option<String>,
}

#[derive(sqlx::FromRow)]
struct RunningDeploymentRow {
    id: Uuid,
    system_id: String,
    revision: i64,
    rollback_of: Option<Uuid>,
    status: String,
    created_at: DateTime<Utc>,
    activation_state: String,
    source_digest: String,
    deployment_plan: Option<sqlx::types::Json<crate::proto::deploy::DeploymentPlan>>,
    admitted_jobs: i64,
    last_admitted_at: Option<DateTime<Utc>>,
}

#[derive(sqlx::FromRow)]
struct CompositionSourceRow {
    space_id: String,
    composition_id: String,
    revision: i64,
    content_digest: String,
    composition_digest: String,
    world_id: String,
    catalog_digest: String,
}

impl From<CompositionSourceRow> for CompositionSource {
    fn from(row: CompositionSourceRow) -> Self {
        Self {
            space_id: row.space_id,
            composition_id: row.composition_id,
            revision: row.revision,
            content_digest: row.content_digest,
            composition_digest: row.composition_digest,
            world_id: row.world_id,
            catalog_digest: row.catalog_digest,
        }
    }
}

impl PostgresRepository {
    /// Atomically guard one composition's world against a second deployment.
    /// The advisory lock serializes callers even when they use different
    /// request keys or reach different Vapi instances. A newly created
    /// submission records the saved revision it came from in the same
    /// transaction; a replay keeps the original's record.
    pub async fn submit_composition(
        &self,
        new: &NewSubmission,
        world_id: &str,
        key_prefix: &str,
        source: &CompositionSource,
    ) -> Result<SubmissionReceipt, ControlPlaneError> {
        let mut transaction = self.pool.begin().await?;
        sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 0))")
            .bind(world_id)
            .execute(&mut *transaction)
            .await?;

        let existing =
            sqlx::query_as::<_, ExistingSubmissionRow>(SELECT_SUBMISSION_BY_IDEMPOTENCY_KEY)
                .bind(&new.submitted_by)
                .bind(&new.idempotency_key)
                .fetch_optional(&mut *transaction)
                .await?;
        if let Some(row) = existing {
            if row.source_digest != new.source_digest
                || row.profile != new.profile
                || row.author_plane != new.author_plane
                || row.tenant_id != new.tenant_id
            {
                return Err(ControlPlaneError::IdempotencyConflict {
                    submitted_by: new.submitted_by.clone(),
                    key: new.idempotency_key.clone(),
                    differences: "submission data".into(),
                });
            }
            return Ok(SubmissionReceipt {
                submission_id: row.id,
                status: row.status,
                source_digest: row.source_digest,
                outcome: SubmissionOutcome::Replayed,
            });
        }

        let active: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM system_deployments WHERE tenant_id = $1 AND system_id = $2 AND desired_state = 'running' AND activation_state IN ('candidate', 'active', 'draining') AND status NOT IN ('failed', 'stopped'))",
        )
        .bind(&new.tenant_id)
        .bind(world_id)
        .fetch_one(&mut *transaction)
        .await?;
        if active {
            return Err(ControlPlaneError::WorldAlreadyDeployed {
                world_id: world_id.into(),
            });
        }

        let in_flight = sqlx::query_as::<_, ReceiptRow>(
            "SELECT s.id, s.status, s.source_digest FROM virlang_submissions s WHERE s.tenant_id = $1 AND s.submitted_by = 'vapi-composer' AND s.idempotency_key LIKE $2 AND (s.status IN ('pending', 'compiling', 'deploying') OR (s.status = 'compiled' AND (NOT EXISTS (SELECT 1 FROM system_deployments d WHERE d.manifest_digest = s.manifest_digest) OR EXISTS (SELECT 1 FROM system_deployments d WHERE d.manifest_digest = s.manifest_digest AND d.desired_state = 'running' AND d.status NOT IN ('failed', 'stopped'))))) ORDER BY s.created_at DESC LIMIT 1",
        )
        .bind(&new.tenant_id)
        .bind(format!("{key_prefix}:%"))
        .fetch_optional(&mut *transaction)
        .await?;
        if let Some(row) = in_flight {
            if row.source_digest != new.source_digest {
                return Err(ControlPlaneError::WorldAlreadyDeployed {
                    world_id: world_id.into(),
                });
            }
            return Ok(SubmissionReceipt {
                submission_id: row.id,
                status: row.status,
                source_digest: row.source_digest,
                outcome: SubmissionOutcome::Replayed,
            });
        }

        let row = sqlx::query_as::<_, ReceiptRow>(INSERT_SUBMISSION)
            .bind(new.id)
            .bind(&new.source)
            .bind(&new.source_digest)
            .bind(&new.profile)
            .bind(&new.author_plane)
            .bind(&new.tenant_id)
            .bind(&new.submitted_by)
            .bind(&new.idempotency_key)
            .fetch_one(&mut *transaction)
            .await?;
        sqlx::query(INSERT_COMPOSITION_SUBMISSION)
            .bind(row.id)
            .bind(&source.space_id)
            .bind(&source.composition_id)
            .bind(source.revision)
            .bind(&source.content_digest)
            .bind(&source.composition_digest)
            .bind(&source.world_id)
            .bind(&source.catalog_digest)
            .execute(&mut *transaction)
            .await?;
        transaction.commit().await?;
        Ok(SubmissionReceipt {
            submission_id: row.id,
            status: row.status,
            source_digest: row.source_digest,
            outcome: SubmissionOutcome::Created,
        })
    }

    /// The saved revision a composer submission was made from, if any.
    pub async fn composition_source(
        &self,
        submission_id: Uuid,
    ) -> Result<Option<CompositionSource>, ControlPlaneError> {
        Ok(
            sqlx::query_as::<_, CompositionSourceRow>(SELECT_COMPOSITION_SOURCE_BY_SUBMISSION)
                .bind(submission_id)
                .fetch_optional(&self.pool)
                .await?
                .map(Into::into),
        )
    }

    /// The most recent revision of a composition that was submitted.
    pub async fn latest_composition_source(
        &self,
        space_id: &str,
        composition_id: &str,
    ) -> Result<Option<CompositionSource>, ControlPlaneError> {
        Ok(
            sqlx::query_as::<_, CompositionSourceRow>(SELECT_LATEST_COMPOSITION_SOURCE)
                .bind(space_id)
                .bind(composition_id)
                .fetch_optional(&self.pool)
                .await?
                .map(Into::into),
        )
    }

    pub async fn running_deployments(
        &self,
        space_id: &str,
    ) -> Result<Vec<RunningDeploymentStatus>, ControlPlaneError> {
        let rows = sqlx::query_as::<_, RunningDeploymentRow>(
            "SELECT d.id, d.system_id, d.revision, d.rollback_of, d.status,
                      d.created_at, d.activation_state, m.source_digest, d.deployment_plan,
                      a.admitted_jobs, a.last_admitted_at
               FROM system_deployments d
               JOIN system_manifests m ON m.digest = d.manifest_digest
               CROSS JOIN LATERAL (
                   SELECT count(DISTINCT o.job_id) AS admitted_jobs, max(j.created_at) AS last_admitted_at
                   FROM dispatch_outbox o JOIN jobs j ON j.id = o.job_id
                   WHERE o.subject COLLATE \"C\" >= 'valle.deployments.' || replace(d.id::text, '-', '') || '.runners.'
                     AND o.subject COLLATE \"C\" < 'valle.deployments.' || replace(d.id::text, '-', '') || '.runners/'
               ) a
               WHERE d.tenant_id = $1 AND
                   ((d.desired_state = 'running' AND d.activation_state IN ('candidate', 'active', 'draining'))
                     OR d.status = 'stopping')
               ORDER BY d.system_id, d.revision DESC",
        )
        .bind(space_id)
        .fetch_all(&self.pool)
        .await?;
        let mut deployments = Vec::with_capacity(rows.len());
        for row in rows {
            let runners = sqlx::query_as::<_, RunnerRow>(
                "SELECT deployment_id, worker_id, worker_kind, plan_bucket, plan_key, plan_digest, status, last_error FROM deployment_workers WHERE deployment_id = $1 ORDER BY worker_id",
            )
            .bind(row.id)
            .fetch_all(&self.pool)
            .await?
            .into_iter()
            .map(|runner| SubmissionRunnerStatus {
                runner_id: runner.worker_id,
                runner_kind: runner.worker_kind,
                status: runner.status,
                plan_bucket: runner.plan_bucket,
                plan_key: runner.plan_key,
                plan_digest: runner.plan_digest,
                last_error: runner.last_error,
            })
            .collect();
            let composition =
                sqlx::query_as::<_, CompositionSourceRow>(SELECT_COMPOSITION_SOURCE_BY_DEPLOYMENT)
                    .bind(row.id)
                    .fetch_optional(&self.pool)
                    .await?
                    .map(Into::into);
            deployments.push(RunningDeploymentStatus {
                deployment: SubmissionDeploymentStatus {
                    deployment_id: row.id,
                    system_id: row.system_id,
                    revision: row.revision,
                    rollback_of: row.rollback_of,
                    status: row.status,
                    created_at: row.created_at,
                    runners,
                },
                activation_state: row.activation_state,
                source_digest: row.source_digest,
                composition,
                routes: row.deployment_plan.into_iter().flat_map(|plan| plan.0.runners)
                    .flat_map(|runner| {
                        let id = runner.plan.tram_id;
                        runner.plan.routes.into_iter().map(move |route| (id.clone(), route))
                    })
                    .collect(),
                admitted_jobs: row.admitted_jobs,
                last_admitted_at: row.last_admitted_at,
            });
        }
        Ok(deployments)
    }

    /// Insert one pending submission, honoring the caller's idempotency key.
    /// A repeated (submitter, key) pair with identical data replays the
    /// original row; the same key with different data conflicts.
    pub async fn submit_submission(
        &self,
        new: &NewSubmission,
    ) -> Result<SubmissionReceipt, ControlPlaneError> {
        let inserted = sqlx::query_as::<_, ReceiptRow>(INSERT_SUBMISSION)
            .bind(new.id)
            .bind(&new.source)
            .bind(&new.source_digest)
            .bind(&new.profile)
            .bind(&new.author_plane)
            .bind(&new.tenant_id)
            .bind(&new.submitted_by)
            .bind(&new.idempotency_key)
            .fetch_optional(&self.pool)
            .await?;
        if let Some(row) = inserted {
            return Ok(SubmissionReceipt {
                submission_id: row.id,
                status: row.status,
                source_digest: row.source_digest,
                outcome: SubmissionOutcome::Created,
            });
        }

        let existing = sqlx::query_as::<_, ExistingSubmissionRow>(
            SELECT_SUBMISSION_BY_IDEMPOTENCY_KEY,
        )
        .bind(&new.submitted_by)
        .bind(&new.idempotency_key)
        .fetch_optional(&self.pool)
        .await?
        .ok_or_else(|| {
            ControlPlaneError::Invalid(format!(
                "idempotency key `{}` for submitter `{}` conflicted but no existing submission was found",
                new.idempotency_key, new.submitted_by
            ))
        })?;

        let mut differences = Vec::new();
        if existing.source_digest != new.source_digest {
            differences.push("source");
        }
        if existing.profile != new.profile {
            differences.push("profile");
        }
        if existing.author_plane != new.author_plane {
            differences.push("author_plane");
        }
        if existing.tenant_id != new.tenant_id {
            differences.push("tenant_id");
        }
        if !differences.is_empty() {
            return Err(ControlPlaneError::IdempotencyConflict {
                submitted_by: new.submitted_by.clone(),
                key: new.idempotency_key.clone(),
                differences: differences.join(", "),
            });
        }

        Ok(SubmissionReceipt {
            submission_id: existing.id,
            status: existing.status,
            source_digest: existing.source_digest,
            outcome: SubmissionOutcome::Replayed,
        })
    }

    /// Load one submission's full observation: lifecycle, diagnostics, and
    /// every deployment/runner planned from its manifest.
    pub async fn submission_status(
        &self,
        id: Uuid,
    ) -> Result<Option<SubmissionStatus>, ControlPlaneError> {
        let Some(row) = sqlx::query_as::<_, SubmissionStatusRow>(SELECT_SUBMISSION_STATUS)
            .bind(id)
            .fetch_optional(&self.pool)
            .await?
        else {
            return Ok(None);
        };

        let (deployments, runners) = match &row.manifest_digest {
            Some(digest) => {
                let deployments = sqlx::query_as::<_, DeploymentRow>(SELECT_SUBMISSION_DEPLOYMENTS)
                    .bind(digest)
                    .fetch_all(&self.pool)
                    .await?;
                let runners = sqlx::query_as::<_, RunnerRow>(SELECT_SUBMISSION_RUNNERS)
                    .bind(digest)
                    .fetch_all(&self.pool)
                    .await?;
                (deployments, runners)
            }
            None => (Vec::new(), Vec::new()),
        };

        let mut runners_by_deployment: BTreeMap<Uuid, Vec<SubmissionRunnerStatus>> =
            BTreeMap::new();
        for runner in runners {
            runners_by_deployment
                .entry(runner.deployment_id)
                .or_default()
                .push(SubmissionRunnerStatus {
                    runner_id: runner.worker_id,
                    runner_kind: runner.worker_kind,
                    status: runner.status,
                    plan_bucket: runner.plan_bucket,
                    plan_key: runner.plan_key,
                    plan_digest: runner.plan_digest,
                    last_error: runner.last_error,
                });
        }
        let deployments = deployments
            .into_iter()
            .map(|deployment| SubmissionDeploymentStatus {
                deployment_id: deployment.id,
                system_id: deployment.system_id,
                revision: deployment.revision,
                rollback_of: deployment.rollback_of,
                status: deployment.status,
                created_at: deployment.created_at,
                runners: runners_by_deployment
                    .remove(&deployment.id)
                    .unwrap_or_default(),
            })
            .collect();

        Ok(Some(SubmissionStatus {
            submission_id: row.id,
            status: row.status,
            profile: row.profile,
            author_plane: row.author_plane,
            tenant_id: row.tenant_id,
            submitted_by: row.submitted_by,
            source_digest: row.source_digest,
            manifest_digest: row.manifest_digest,
            diagnostics: row.diagnostics,
            created_at: row.created_at,
            claimed_at: row.claimed_at,
            completed_at: row.completed_at,
            deployments,
        }))
    }

    pub async fn claim_submissions(
        &self,
        worker_id: Uuid,
        limit: i64,
    ) -> Result<Vec<ValangSubmission>, ControlPlaneError> {
        Ok(sqlx::query_as(CLAIM_SUBMISSIONS)
            .bind(worker_id)
            .bind(limit)
            .fetch_all(&self.pool)
            .await?)
    }

    pub async fn complete_submission(
        &self,
        id: Uuid,
        digest: &str,
    ) -> Result<(), ControlPlaneError> {
        sqlx::query(COMPLETE_SUBMISSION)
            .bind(id)
            .bind(digest)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn reject_submission(
        &self,
        id: Uuid,
        diagnostic: &str,
    ) -> Result<(), ControlPlaneError> {
        sqlx::query(REJECT_SUBMISSION)
            .bind(id)
            .bind(serde_json::json!({"message": diagnostic}))
            .execute(&self.pool)
            .await?;
        Ok(())
    }
}
