use sqlx::{PgPool, Row};
use uuid::Uuid;
use virlang::{ManifestDeclaration, VirlangManifest};

use crate::{
    ComponentRelease, ControlPlaneError, DispatchJob, OutboxMessage, VirlangSubmission,
    deploy::DeploymentReceipt, sql, systems::topology,
};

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
        let diagnostics = serde_json::json!({"message": diagnostic});
        sqlx::query(sql::REJECT_SUBMISSION)
            .bind(id)
            .bind(diagnostics)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn stage_manifest(
        &self,
        source: &str,
        manifest: &VirlangManifest,
    ) -> Result<String, ControlPlaneError> {
        let subsystem = manifest
            .declarations
            .iter()
            .find_map(|declaration| match declaration {
                ManifestDeclaration::Subsystem(value) => Some(value.id.as_str()),
                _ => None,
            })
            .ok_or_else(|| ControlPlaneError::Invalid("source contains no subsystem".into()))?;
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
        let subsystem = manifest
            .declarations
            .iter()
            .find_map(|declaration| match declaration {
                ManifestDeclaration::Subsystem(value) => Some(value.id.as_str()),
                _ => None,
            })
            .ok_or_else(|| ControlPlaneError::Invalid("source contains no subsystem".into()))?;
        let graph = topology(manifest)?;
        let mut transaction = self.pool.begin().await?;
        for node in graph.nodes {
            sqlx::query(sql::INSERT_NODE)
                .bind(&digest)
                .bind(node.id)
                .bind(node.kind)
                .bind(subsystem)
                .bind(sqlx::types::Json(node.detail))
                .execute(&mut *transaction)
                .await?;
        }
        for edge in graph.edges {
            sqlx::query(sql::INSERT_EDGE)
                .bind(&digest)
                .bind(edge.contract)
                .bind(edge.producer)
                .bind(edge.consumer)
                .execute(&mut *transaction)
                .await?;
        }
        for owner in graph.resources {
            sqlx::query(sql::INSERT_RESOURCE_OWNER)
                .bind(&digest)
                .bind(owner.resource)
                .bind(owner.owner_id)
                .bind(owner.owner_kind)
                .execute(&mut *transaction)
                .await?;
        }
        sqlx::query(sql::INSERT_SYSTEM_DEPLOYMENT)
            .bind(receipt.deployment_id)
            .bind(digest)
            .bind(submission.tenant_id.as_deref().unwrap_or("system"))
            .execute(&mut *transaction)
            .await?;
        for worker in &receipt.workers {
            sqlx::query(sql::INSERT_DEPLOYMENT_WORKER)
                .bind(receipt.deployment_id)
                .bind(digest)
                .bind(&worker.worker_id)
                .bind(&worker.worker_kind)
                .bind(worker.minimum_replicas as i32)
                .bind(worker.maximum_replicas as i32)
                .bind(worker.desired_replicas as i32)
                .bind(&worker.input_subject)
                .bind(&worker.output_subject)
                .bind(&worker.plan_bucket)
                .bind(&worker.plan_key)
                .bind(&worker.plan_digest)
                .bind("active")
                .execute(&mut *transaction)
                .await?;
            for instance in &worker.instances {
                sqlx::query(sql::INSERT_DEPLOYMENT_INSTANCE)
                    .bind(receipt.deployment_id)
                    .bind(&worker.worker_id)
                    .bind(instance.replica as i32)
                    .bind(&instance.container_id)
                    .bind(&instance.container_name)
                    .bind(&instance.status)
                    .execute(&mut *transaction)
                    .await?;
            }
        }
        for role in &receipt.retained_roles {
            sqlx::query(sql::INSERT_DEPLOYMENT_WORKER)
                .bind(receipt.deployment_id)
                .bind(digest)
                .bind(&role.id)
                .bind(&role.kind)
                .bind(role.minimum_replicas as i32)
                .bind(role.maximum_replicas as i32)
                .bind(0_i32)
                .bind(Option::<String>::None)
                .bind(Option::<String>::None)
                .bind(Option::<String>::None)
                .bind(Option::<String>::None)
                .bind(Option::<String>::None)
                .bind("retained")
                .execute(&mut *transaction)
                .await?;
        }
        sqlx::query(sql::ACTIVATE_MANIFEST)
            .bind(digest)
            .execute(&mut *transaction)
            .await?;
        sqlx::query(sql::COMPLETE_SUBMISSION)
            .bind(submission.id)
            .bind(digest)
            .execute(&mut *transaction)
            .await?;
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
        let mut messages = sqlx::query_as(sql::CLAIM_DISPATCH_OUTBOX)
            .bind(worker_id)
            .bind(limit)
            .fetch_all(&self.pool)
            .await?;
        let remaining = limit.saturating_sub(messages.len() as i64);
        if remaining > 0 {
            messages.extend(
                sqlx::query_as(sql::CLAIM_CONTROL_OUTBOX)
                    .bind(worker_id)
                    .bind(remaining)
                    .fetch_all(&self.pool)
                    .await?,
            );
        }
        Ok(messages)
    }

    pub async fn mark_published(&self, id: Uuid) -> Result<(), ControlPlaneError> {
        sqlx::query(sql::MARK_DISPATCH_PUBLISHED)
            .bind(id)
            .execute(&self.pool)
            .await?;
        sqlx::query(sql::MARK_CONTROL_PUBLISHED)
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn release_claim(&self, id: Uuid, error: &str) -> Result<(), ControlPlaneError> {
        sqlx::query(sql::RELEASE_DISPATCH_CLAIM)
            .bind(id)
            .bind(error)
            .execute(&self.pool)
            .await?;
        sqlx::query(sql::RELEASE_CONTROL_CLAIM)
            .bind(id)
            .bind(error)
            .execute(&self.pool)
            .await?;
        Ok(())
    }
}
