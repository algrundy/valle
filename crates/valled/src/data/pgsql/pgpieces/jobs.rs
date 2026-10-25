use chrono::{DateTime, Utc};
use sqlx::{PgConnection, Row};
use uuid::Uuid;
use valle_core::transport::WorkEnvelope;

use crate::{
    data::pgsql::{
        pgpieces::transforms::active_transform,
        postgres::PostgresRepository,
        queries::{
            insert::{
                INSERT_DISPATCH, INSERT_JOB, INSERT_SCHEDULED_JOB, INSERT_TRANSFORM_JOB_SELECTION,
            },
            select::{
                LOCK_TRANSFORM_JOB_IDEMPOTENCY, SELECT_SCHEDULED_JOB,
                SELECT_TRANSFORM_JOB_SELECTION,
            },
        },
    },
    proto::{
        domain::DispatchJob,
        error::ControlPlaneError,
        transform::{TransformBindingAuthority, TransformRevisionRecord},
    },
};

/// What a transform job is scheduled against, and the idempotency scope
/// that decides whether a repeated request is a replay.
#[derive(Debug, Clone)]
pub struct TransformJobSelection<'a> {
    pub binding: &'a TransformBindingAuthority,
    pub transform_id: &'a str,
    /// Separates tenants that happen to choose the same idempotency key.
    pub scope_key: String,
    pub idempotency_key: &'a str,
    /// Digest of the request fields a replay must repeat exactly.
    pub request_digest: String,
}

/// The idempotency scope of an ordinary (non-transform) scheduled job.
#[derive(Debug, Clone)]
pub struct ScheduledJobSelection<'a> {
    pub world_id: &'a str,
    pub binding_id: &'a str,
    pub scope_key: String,
    pub idempotency_key: &'a str,
    /// Digest of the request fields a replay must repeat exactly.
    pub request_digest: String,
}

impl PostgresRepository {
    /// Enqueues `build()`'s dispatch once per idempotency key. A repeated key
    /// with the same request returns the original dispatch (same job id, no
    /// new outbox row); with a different request it is a conflict.
    pub async fn enqueue_idempotent_job<F>(
        &self,
        selection: ScheduledJobSelection<'_>,
        build: F,
    ) -> Result<DispatchJob, ControlPlaneError>
    where
        F: FnOnce() -> Result<DispatchJob, ControlPlaneError>,
    {
        let mut transaction = self.pool.begin().await?;
        sqlx::query(LOCK_TRANSFORM_JOB_IDEMPOTENCY)
            .bind(format!(
                "scheduled-job\u{1f}{}\u{1f}{}\u{1f}{}\u{1f}{}",
                selection.world_id,
                selection.binding_id,
                selection.scope_key,
                selection.idempotency_key
            ))
            .execute(&mut *transaction)
            .await?;
        if let Some(row) = sqlx::query(SELECT_SCHEDULED_JOB)
            .bind(selection.world_id)
            .bind(selection.binding_id)
            .bind(&selection.scope_key)
            .bind(selection.idempotency_key)
            .fetch_optional(&mut *transaction)
            .await?
        {
            let request_digest: String = row.try_get("request_digest")?;
            if request_digest != selection.request_digest {
                return Err(ControlPlaneError::JobIdempotencyConflict {
                    binding_id: selection.binding_id.to_owned(),
                    key: selection.idempotency_key.to_owned(),
                });
            }
            let dispatch = DispatchJob {
                dispatch_id: row.try_get::<Uuid, _>("dispatch_id")?,
                subject: row.try_get("subject")?,
                envelope: row
                    .try_get::<sqlx::types::Json<WorkEnvelope>, _>("payload")?
                    .0,
                created_at: row.try_get::<DateTime<Utc>, _>("created_at")?,
            };
            transaction.commit().await?;
            return Ok(dispatch);
        }
        let dispatch = build()?;
        insert_dispatch(&mut transaction, &dispatch).await?;
        sqlx::query(INSERT_SCHEDULED_JOB)
            .bind(dispatch.dispatch_id)
            .bind(selection.world_id)
            .bind(selection.binding_id)
            .bind(&selection.scope_key)
            .bind(selection.idempotency_key)
            .bind(&selection.request_digest)
            .execute(&mut *transaction)
            .await?;
        transaction.commit().await?;
        Ok(dispatch)
    }

    pub async fn enqueue_job(&self, job: &DispatchJob) -> Result<(), ControlPlaneError> {
        let mut transaction = self.pool.begin().await?;
        insert_dispatch(&mut transaction, job).await?;
        transaction.commit().await?;
        Ok(())
    }

    /// Resolves the transform's active revision, pins its exact digest into
    /// the job, and writes job, outbox message, and selection in one
    /// transaction.
    ///
    /// A request repeating an idempotency key returns the original dispatch —
    /// with the digest it was originally pinned to, even if activation has
    /// since moved — or fails when its inputs differ.
    pub async fn enqueue_transform_job<F>(
        &self,
        selection: TransformJobSelection<'_>,
        build: F,
    ) -> Result<DispatchJob, ControlPlaneError>
    where
        F: FnOnce(&TransformRevisionRecord) -> Result<DispatchJob, ControlPlaneError>,
    {
        let binding = selection.binding;
        let mut transaction = self.pool.begin().await?;
        // Serializes concurrent first attempts at one key; the unique index is
        // the backstop if anything ever bypasses this path.
        sqlx::query(LOCK_TRANSFORM_JOB_IDEMPOTENCY)
            .bind(format!(
                "transform-job\u{1f}{}\u{1f}{}\u{1f}{}\u{1f}{}",
                binding.world_id,
                binding.binding_id,
                selection.scope_key,
                selection.idempotency_key
            ))
            .execute(&mut *transaction)
            .await?;

        if let Some(row) = sqlx::query(SELECT_TRANSFORM_JOB_SELECTION)
            .bind(&binding.world_id)
            .bind(&binding.binding_id)
            .bind(&selection.scope_key)
            .bind(selection.idempotency_key)
            .fetch_optional(&mut *transaction)
            .await?
        {
            let request_digest: String = row.try_get("request_digest")?;
            if request_digest != selection.request_digest {
                return Err(ControlPlaneError::JobIdempotencyConflict {
                    binding_id: binding.binding_id.clone(),
                    key: selection.idempotency_key.to_owned(),
                });
            }
            let envelope = row
                .try_get::<sqlx::types::Json<WorkEnvelope>, _>("payload")?
                .0;
            let dispatch = DispatchJob {
                dispatch_id: row.try_get::<Uuid, _>("dispatch_id")?,
                subject: row.try_get("subject")?,
                envelope,
                created_at: row.try_get::<DateTime<Utc>, _>("created_at")?,
            };
            transaction.commit().await?;
            return Ok(dispatch);
        }

        let record =
            active_transform(&mut transaction, &binding.namespace, selection.transform_id).await?;
        if !record.is_compatible_with(binding) {
            return Err(ControlPlaneError::TransformUnavailable(format!(
                "active revision {} of transform `{}` does not match binding `{}` contracts",
                record.reference.revision, record.reference.id, binding.binding_id
            )));
        }
        let dispatch = build(&record)?;
        let pinned = dispatch
            .envelope
            .job
            .native_service
            .as_ref()
            .and_then(|target| target.transform.as_ref());
        if pinned != Some(&record.reference) {
            return Err(ControlPlaneError::Invalid(
                "scheduled transform job does not carry the resolved revision".into(),
            ));
        }

        insert_dispatch(&mut transaction, &dispatch).await?;
        sqlx::query(INSERT_TRANSFORM_JOB_SELECTION)
            .bind(dispatch.dispatch_id)
            .bind(&binding.world_id)
            .bind(&binding.binding_id)
            .bind(&selection.scope_key)
            .bind(selection.idempotency_key)
            .bind(&selection.request_digest)
            .bind(&binding.namespace.tenant_id)
            .bind(&binding.namespace.space_id)
            .bind(&record.reference.id)
            .bind(record.reference.revision as i32)
            .bind(record.reference.digest.hex())
            .execute(&mut *transaction)
            .await?;
        transaction.commit().await?;
        Ok(dispatch)
    }
}

async fn insert_dispatch(
    connection: &mut PgConnection,
    job: &DispatchJob,
) -> Result<(), ControlPlaneError> {
    let envelope = &job.envelope;
    envelope
        .validate_for(&envelope.system_id, &envelope.tram_id)
        .map_err(|error| ControlPlaneError::Invalid(error.to_string()))?;
    sqlx::query(INSERT_JOB)
        .bind(job.dispatch_id)
        .bind(Uuid::parse_str(&envelope.job.execution.execution_id).unwrap_or(job.dispatch_id))
        .bind(&envelope.system_id)
        .bind(sqlx::types::Json(&envelope.job.execution.scope))
        .bind(sqlx::types::Json(&envelope.job))
        .execute(&mut *connection)
        .await?;
    sqlx::query(INSERT_DISPATCH)
        .bind(job.dispatch_id)
        .bind(job.dispatch_id)
        .bind(&job.subject)
        .bind(sqlx::types::Json(envelope))
        .execute(&mut *connection)
        .await?;
    Ok(())
}
