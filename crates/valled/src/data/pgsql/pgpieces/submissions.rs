use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use uuid::Uuid;

use crate::{
    data::pgsql::{
        postgres::PostgresRepository,
        queries::{
            insert::INSERT_SUBMISSION,
            select::{
                SELECT_SUBMISSION_BY_IDEMPOTENCY_KEY, SELECT_SUBMISSION_DEPLOYMENTS,
                SELECT_SUBMISSION_RUNNERS, SELECT_SUBMISSION_STATUS,
            },
            update::{CLAIM_SUBMISSIONS, COMPLETE_SUBMISSION, REJECT_SUBMISSION},
        },
    },
    proto::{
        domain::{
            NewSubmission, SubmissionDeploymentStatus, SubmissionOutcome, SubmissionReceipt,
            SubmissionRunnerStatus, SubmissionStatus, ValangSubmission,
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

impl PostgresRepository {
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
