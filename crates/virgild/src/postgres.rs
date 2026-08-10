use async_trait::async_trait;
use sqlx::{PgPool, Row};
use uuid::Uuid;

use crate::{
    ComponentRelease, ControlPlaneError, ControlPlaneRepository, DispatchJob, OutboxMessage,
};

pub struct PostgresRepository {
    pool: PgPool,
}

impl PostgresRepository {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

#[async_trait]
impl ControlPlaneRepository for PostgresRepository {
    async fn register_release(&self, release: &ComponentRelease) -> Result<(), ControlPlaneError> {
        let result = sqlx::query(
            "INSERT INTO component_releases
             (component_id, version, abi, release)
             VALUES ($1, $2, $3, $4)
             ON CONFLICT (component_id, version) DO UPDATE
             SET release = component_releases.release
             WHERE component_releases.release = EXCLUDED.release",
        )
        .bind(&release.component_id)
        .bind(&release.version)
        .bind(release.descriptor.abi.as_str())
        .bind(sqlx::types::Json(release))
        .execute(&self.pool)
        .await?;
        if result.rows_affected() == 0 {
            return Err(ControlPlaneError::Invalid(format!(
                "release {}@{} is immutable and already has different content",
                release.component_id, release.version
            )));
        }
        Ok(())
    }

    async fn activate_release(
        &self,
        component_id: &str,
        version: &str,
    ) -> Result<(), ControlPlaneError> {
        let mut transaction = self.pool.begin().await?;
        let exists = sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS(
                SELECT 1 FROM component_releases
                WHERE component_id = $1 AND version = $2
             )",
        )
        .bind(component_id)
        .bind(version)
        .fetch_one(&mut *transaction)
        .await?;
        if !exists {
            return Err(ControlPlaneError::ReleaseNotFound {
                component_id: component_id.to_owned(),
                version: version.to_owned(),
            });
        }
        sqlx::query("UPDATE component_releases SET active = false WHERE component_id = $1")
            .bind(component_id)
            .execute(&mut *transaction)
            .await?;
        sqlx::query(
            "UPDATE component_releases SET active = true
             WHERE component_id = $1 AND version = $2",
        )
        .bind(component_id)
        .bind(version)
        .execute(&mut *transaction)
        .await?;
        transaction.commit().await?;
        Ok(())
    }

    async fn resolve_release(
        &self,
        component_id: &str,
        version: Option<&str>,
    ) -> Result<ComponentRelease, ControlPlaneError> {
        let row = sqlx::query(
            "SELECT release FROM component_releases
             WHERE component_id = $1
               AND (($2::text IS NOT NULL AND version = $2) OR ($2 IS NULL AND active))
             LIMIT 1",
        )
        .bind(component_id)
        .bind(version)
        .fetch_optional(&self.pool)
        .await?;
        let row = row.ok_or_else(|| match version {
            Some(version) => ControlPlaneError::ReleaseNotFound {
                component_id: component_id.to_owned(),
                version: version.to_owned(),
            },
            None => ControlPlaneError::NoActiveRelease(component_id.to_owned()),
        })?;
        Ok(row
            .try_get::<sqlx::types::Json<ComponentRelease>, _>("release")?
            .0)
    }

    async fn enqueue_job(&self, job: &DispatchJob) -> Result<(), ControlPlaneError> {
        let mut transaction = self.pool.begin().await?;
        sqlx::query(
            "INSERT INTO jobs (id, execution_id, subsystem, scope, payload)
             VALUES ($1, $2, $3, $4, $5)",
        )
        .bind(job.dispatch_id)
        .bind(
            uuid::Uuid::parse_str(&job.resolved.execution.execution_id).unwrap_or(job.dispatch_id),
        )
        .bind(&job.subsystem)
        .bind(sqlx::types::Json(&job.resolved.execution.scope))
        .bind(sqlx::types::Json(&job.resolved))
        .execute(&mut *transaction)
        .await?;
        sqlx::query(
            "INSERT INTO dispatch_outbox (id, job_id, subject, payload)
             VALUES ($1, $2, $3, $4)",
        )
        .bind(job.dispatch_id)
        .bind(job.dispatch_id)
        .bind(format!("virgil.jobs.{}", job.subsystem))
        .bind(sqlx::types::Json(&job.resolved))
        .execute(&mut *transaction)
        .await?;
        transaction.commit().await?;
        Ok(())
    }

    async fn claim_outbox(
        &self,
        worker_id: Uuid,
        limit: i64,
    ) -> Result<Vec<OutboxMessage>, ControlPlaneError> {
        let mut messages = sqlx::query_as::<_, OutboxMessage>(
            "WITH candidates AS (
                SELECT id FROM dispatch_outbox
                WHERE published_at IS NULL
                  AND (claimed_until IS NULL OR claimed_until < now())
                  AND available_at <= now()
                ORDER BY created_at
                FOR UPDATE SKIP LOCKED
                LIMIT $2
             )
             UPDATE dispatch_outbox AS outbox
             SET claimed_by = $1,
                 claimed_until = now() + interval '30 seconds',
                 attempts = attempts + 1
             FROM candidates
             WHERE outbox.id = candidates.id
             RETURNING outbox.id, outbox.subject, outbox.payload, outbox.attempts",
        )
        .bind(worker_id)
        .bind(limit)
        .fetch_all(&self.pool)
        .await?;
        let remaining = limit.saturating_sub(messages.len() as i64);
        if remaining > 0 {
            let mut control = sqlx::query_as::<_, OutboxMessage>(
                "WITH candidates AS (
                    SELECT id FROM control_outbox
                    WHERE published_at IS NULL
                      AND (claimed_until IS NULL OR claimed_until < now())
                      AND available_at <= now()
                    ORDER BY created_at
                    FOR UPDATE SKIP LOCKED
                    LIMIT $2
                 )
                 UPDATE control_outbox AS outbox
                 SET claimed_by = $1,
                     claimed_until = now() + interval '30 seconds',
                     attempts = attempts + 1
                 FROM candidates
                 WHERE outbox.id = candidates.id
                 RETURNING outbox.id, outbox.subject, outbox.payload, outbox.attempts",
            )
            .bind(worker_id)
            .bind(remaining)
            .fetch_all(&self.pool)
            .await?;
            messages.append(&mut control);
        }
        Ok(messages)
    }

    async fn mark_published(&self, id: Uuid) -> Result<(), ControlPlaneError> {
        sqlx::query(
            "UPDATE dispatch_outbox
             SET published_at = now(), claimed_by = NULL, claimed_until = NULL
             WHERE id = $1",
        )
        .bind(id)
        .execute(&self.pool)
        .await?;
        sqlx::query(
            "UPDATE control_outbox
             SET published_at = now(), claimed_by = NULL, claimed_until = NULL
             WHERE id = $1",
        )
        .bind(id)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    async fn release_claim(&self, id: Uuid, error: &str) -> Result<(), ControlPlaneError> {
        sqlx::query(
            "UPDATE dispatch_outbox
             SET claimed_by = NULL,
                 claimed_until = NULL,
                 available_at = now() + make_interval(secs => LEAST(300, attempts * attempts)),
                 last_error = $2
             WHERE id = $1",
        )
        .bind(id)
        .bind(error)
        .execute(&self.pool)
        .await?;
        sqlx::query(
            "UPDATE control_outbox
             SET claimed_by = NULL,
                 claimed_until = NULL,
                 available_at = now() + make_interval(secs => LEAST(300, attempts * attempts)),
                 last_error = $2
             WHERE id = $1",
        )
        .bind(id)
        .bind(error)
        .execute(&self.pool)
        .await?;
        Ok(())
    }
}
