use sqlx::{PgPool, Postgres, Row, Transaction};
use uuid::Uuid;
use virlang::{ManifestDeclaration, VirlangManifest};

use crate::{
    data::pgsql::{
        aux::{finish_manifest_activation, insert_system_deployment, subsystem_id},
        outbox::Outbox,
        sql,
    },
    deploy::deploy_config::DeploymentReceipt,
    deploy::graph::topology,
    proto::{
        domain::{ComponentRelease, DispatchJob, OutboxMessage, VirlangSubmission},
        error::ControlPlaneError,
    },
};

type PgTransaction<'a> = Transaction<'a, Postgres>;

#[derive(Clone)]
pub struct PostgresRepository {
    pool: PgPool,
}

impl PostgresRepository {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }

    pub fn pool(&self) -> &PgPool {
        &self.pool
    }

    pub async fn claim_submissions(
        &self,
        worker_id: Uuid,
        limit: i64,
    ) -> Result<Vec<VirlangSubmission>, ControlPlaneError> {
        Ok(sqlx::query_as(sql::CLAIM_SUBMISSIONS)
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
        sqlx::query(sql::COMPLETE_SUBMISSION)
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
        sqlx::query(sql::REJECT_SUBMISSION)
            .bind(id)
            .bind(serde_json::json!({"message": diagnostic}))
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn stage_manifest(
        &self,
        source: &str,
        manifest: &VirlangManifest,
    ) -> Result<String, ControlPlaneError> {
        let subsystem = subsystem_id(manifest)?;
        let bytes = serde_json::to_vec(manifest)?;
        let digest = blake3::hash(&bytes).to_hex().to_string();
        let source_digest = blake3::hash(source.as_bytes()).to_hex().to_string();
        sqlx::query(sql::INSERT_MANIFEST)
            .bind(&digest)
            .bind(subsystem)
            .bind(source_digest)
            .bind(source.len() as i64)
            .bind(bytes.len() as i64)
            .bind(sqlx::types::Json(manifest))
            .bind(bytes)
            .execute(&self.pool)
            .await?;
        Ok(digest)
    }

    pub async fn activate_manifest(
        &self,
        submission: &VirlangSubmission,
        digest: &str,
        manifest: &VirlangManifest,
        receipt: &DeploymentReceipt,
    ) -> Result<(), ControlPlaneError> {
        let subsystem = subsystem_id(manifest)?;
        let graph = topology(manifest)?;
        let mut transaction = self.pool.begin().await?;

        for node in graph.nodes {
            sqlx::query(sql::INSERT_NODE)
                .bind(digest)
                .bind(node.id)
                .bind(node.kind)
                .bind(subsystem)
                .bind(sqlx::types::Json(node.detail))
                .execute(&mut *transaction)
                .await?;
        }
        for edge in graph.edges {
            sqlx::query(sql::INSERT_EDGE)
                .bind(digest)
                .bind(edge.contract)
                .bind(edge.producer)
                .bind(edge.consumer)
                .execute(&mut *transaction)
                .await?;
        }
        for owner in graph.resources {
            sqlx::query(sql::INSERT_RESOURCE_OWNER)
                .bind(digest)
                .bind(owner.resource)
                .bind(owner.owner_id)
                .bind(owner.owner_kind)
                .execute(&mut *transaction)
                .await?;
        }

        insert_system_deployment(&mut transaction, submission, digest, receipt).await?;
        finish_manifest_activation(&mut transaction, submission.id, digest).await?;
        transaction.commit().await?;
        Ok(())
    }

    pub async fn fail_manifest_deployment(
        &self,
        submission_id: Uuid,
        digest: &str,
        error: &str,
    ) -> Result<(), ControlPlaneError> {
        let mut transaction = self.pool.begin().await?;
        sqlx::query(sql::FAIL_MANIFEST_DEPLOYMENT)
            .bind(digest)
            .execute(&mut *transaction)
            .await?;
        sqlx::query(sql::REJECT_SUBMISSION)
            .bind(submission_id)
            .bind(serde_json::json!({"phase":"deployment", "message":error}))
            .execute(&mut *transaction)
            .await?;
        transaction.commit().await?;
        Ok(())
    }

    pub async fn register_release(
        &self,
        release: &ComponentRelease,
    ) -> Result<(), ControlPlaneError> {
        let result = sqlx::query(sql::REGISTER_RELEASE)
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

    pub async fn activate_release(
        &self,
        component_id: &str,
        version: &str,
    ) -> Result<(), ControlPlaneError> {
        let mut transaction = self.pool.begin().await?;
        let exists = sqlx::query_scalar::<_, bool>(sql::RELEASE_EXISTS)
            .bind(component_id)
            .bind(version)
            .fetch_one(&mut *transaction)
            .await?;
        if !exists {
            return Err(ControlPlaneError::ReleaseNotFound {
                component_id: component_id.into(),
                version: version.into(),
            });
        }
        sqlx::query(sql::DEACTIVATE_RELEASES)
            .bind(component_id)
            .execute(&mut *transaction)
            .await?;
        sqlx::query(sql::ACTIVATE_RELEASE)
            .bind(component_id)
            .bind(version)
            .execute(&mut *transaction)
            .await?;
        transaction.commit().await?;
        Ok(())
    }

    pub async fn resolve_release(
        &self,
        component_id: &str,
        version: Option<&str>,
    ) -> Result<ComponentRelease, ControlPlaneError> {
        let row = sqlx::query(sql::RESOLVE_RELEASE)
            .bind(component_id)
            .bind(version)
            .fetch_optional(&self.pool)
            .await?;
        let row = row.ok_or_else(|| match version {
            Some(version) => ControlPlaneError::ReleaseNotFound {
                component_id: component_id.into(),
                version: version.into(),
            },
            None => ControlPlaneError::NoActiveRelease(component_id.into()),
        })?;
        Ok(row
            .try_get::<sqlx::types::Json<ComponentRelease>, _>("release")?
            .0)
    }

    pub async fn enqueue_job(&self, job: &DispatchJob) -> Result<(), ControlPlaneError> {
        let mut transaction = self.pool.begin().await?;
        sqlx::query(sql::INSERT_JOB)
            .bind(job.dispatch_id)
            .bind(Uuid::parse_str(&job.resolved.execution.execution_id).unwrap_or(job.dispatch_id))
            .bind(&job.subsystem)
            .bind(sqlx::types::Json(&job.resolved.execution.scope))
            .bind(sqlx::types::Json(&job.resolved))
            .execute(&mut *transaction)
            .await?;
        sqlx::query(sql::INSERT_DISPATCH)
            .bind(job.dispatch_id)
            .bind(job.dispatch_id)
            .bind(format!("virgil.jobs.{}", job.subsystem))
            .bind(sqlx::types::Json(&job.resolved))
            .execute(&mut *transaction)
            .await?;
        transaction.commit().await?;
        Ok(())
    }

    pub async fn claim_outbox(
        &self,
        worker_id: Uuid,
        limit: i64,
    ) -> Result<Vec<OutboxMessage>, ControlPlaneError> {
        let mut messages = Vec::new();
        for (index, outbox) in Outbox::ALL.into_iter().enumerate() {
            let remaining = limit.saturating_sub(messages.len() as i64);
            // Preserve the original behavior: dispatch is always queried first,
            // and control is queried only when dispatch did not fill the limit.
            if index > 0 && remaining <= 0 {
                break;
            }
            messages.extend(
                sqlx::query_as(outbox.claim_sql())
                    .bind(worker_id)
                    .bind(remaining)
                    .fetch_all(&self.pool)
                    .await?,
            );
        }
        Ok(messages)
    }

    pub async fn mark_published(&self, id: Uuid) -> Result<(), ControlPlaneError> {
        for outbox in Outbox::ALL {
            sqlx::query(outbox.published_sql())
                .bind(id)
                .execute(&self.pool)
                .await?;
        }
        Ok(())
    }

    pub async fn release_claim(&self, id: Uuid, error: &str) -> Result<(), ControlPlaneError> {
        for outbox in Outbox::ALL {
            sqlx::query(outbox.release_sql())
                .bind(id)
                .bind(error)
                .execute(&self.pool)
                .await?;
        }
        Ok(())
    }
}
