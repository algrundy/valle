mod aux;

use chrono::{DateTime, Utc};
use sqlx::PgTransaction;
use uuid::Uuid;
use valang::ValangManifest;

use crate::{
    data::pgsql::{
        manifest::aux::{finish_promotion, mark_submission_deploying, validate_deployments},
        pgpieces::{
            deploy::insert_candidate_deployment, system_plans::activate_system_plans,
            transforms::preflight_deployment_transforms,
        },
        postgres::PostgresRepository,
        queries::{
            insert::{
                INSERT_EDGE, INSERT_MANIFEST, INSERT_MANIFEST_SYSTEM, INSERT_NODE,
                INSERT_RESOURCE_OWNER,
            },
            select::{LOCK_WORLD_DEPLOYMENTS, SELECT_ACTIVE_DEPLOYMENT_FOR_WORLD},
            update::{
                ABORT_CANDIDATE_DEPLOYMENT, DELETE_DEPLOYMENT_RUNTIME_INSTANCES,
                DRAIN_ACTIVE_DEPLOYMENT, FAIL_MANIFEST_DEPLOYMENT,
                FINISH_ABORT_CANDIDATE_DEPLOYMENT, PROMOTE_CANDIDATE_DEPLOYMENT,
                RECORD_ABORT_CLEANUP_FAILURE, REJECT_SUBMISSION, STOP_DEPLOYMENT_WORKERS,
            },
        },
    },
    deploy::{graph::topology, runtime::RuntimeActuator},
    proto::{deploy::DeploymentPlan, domain::ValangSubmission, error::ControlPlaneError},
};

struct ManifestRecord {
    digest: String,
    system_ids: Vec<String>,
    source_digest: String,
    source_size: i64,
    bytes: Vec<u8>,
}

impl ManifestRecord {
    fn new(source: &str, manifest: &ValangManifest) -> Result<Self, ControlPlaneError> {
        if manifest.worlds.is_empty() {
            return Err(ControlPlaneError::Invalid(
                "source contains no world".into(),
            ));
        }
        let bytes = serde_json::to_vec(manifest)?;
        Ok(Self {
            digest: blake3::hash(&bytes).to_hex().to_string(),
            system_ids: manifest
                .worlds
                .iter()
                .map(|world| world.id.clone())
                .collect(),
            source_digest: blake3::hash(source.as_bytes()).to_hex().to_string(),
            source_size: source.len() as i64,
            bytes,
        })
    }
}

impl PostgresRepository {
    pub async fn component_manifest(
        &self,
        source: &str,
        manifest: &ValangManifest,
    ) -> Result<String, ControlPlaneError> {
        let record = ManifestRecord::new(source, manifest)?;
        let mut transaction = self.pool.begin().await?;
        sqlx::query(INSERT_MANIFEST)
            .bind(&record.digest)
            .bind(&record.source_digest)
            .bind(record.source_size)
            .bind(record.bytes.len() as i64)
            .bind(sqlx::types::Json(manifest))
            .bind(&record.bytes)
            .execute(&mut *transaction)
            .await?;
        for (ordinal, system_id) in record.system_ids.iter().enumerate() {
            sqlx::query(INSERT_MANIFEST_SYSTEM)
                .bind(&record.digest)
                .bind(system_id)
                .bind(ordinal as i32)
                .execute(&mut *transaction)
                .await?;
        }
        transaction.commit().await?;
        Ok(record.digest)
    }

    /// Stages every deployment in a manifest as a candidate revision, one per
    /// world. Candidates do not touch `active_ecs_system_plans` and do not
    /// affect any world's current active revision — they only become
    /// authoritative once [`Self::promote_manifest_deployments`] confirms
    /// they are healthy.
    pub async fn stage_manifest_deployments(
        &self,
        submission: &ValangSubmission,
        digest: &str,
        manifest: &ValangManifest,
        deployments: &[DeploymentPlan],
        claimed_until: DateTime<Utc>,
    ) -> Result<(), ControlPlaneError> {
        validate_deployments(digest, manifest, deployments)?;
        let mut transaction = self.pool.begin().await?;
        for world in &manifest.worlds {
            let graph = topology(manifest, world)?;
            insert_topology(&mut transaction, digest, &world.id, graph).await?;
        }
        // `insert_candidate_deployment` takes a world-scoped advisory lock. A
        // stable order prevents two multi-world submissions from taking the
        // same locks in opposite order and deadlocking.
        let mut ordered_deployments = deployments.iter().collect::<Vec<_>>();
        ordered_deployments.sort_by(|left, right| left.world_id.cmp(&right.world_id));
        for deployment in ordered_deployments {
            insert_candidate_deployment(&mut transaction, submission, digest, deployment, None)
                .await?;
        }
        mark_submission_deploying(&mut transaction, submission.id, digest, claimed_until).await?;
        transaction.commit().await?;
        Ok(())
    }

    /// Promotes every candidate revision named in `deployments` to active,
    /// one world at a time in a stable lock order, all inside a single
    /// transaction. Any world whose candidate is not healthy aborts the
    /// whole promotion, so a multi-world manifest can never end up
    /// half-activated.
    pub async fn promote_manifest_deployments(
        &self,
        submission_id: Uuid,
        digest: &str,
        deployments: &[DeploymentPlan],
    ) -> Result<(), ControlPlaneError> {
        let mut transaction = self.pool.begin().await?;
        let mut ordered_deployments = deployments.iter().collect::<Vec<_>>();
        ordered_deployments.sort_by(|left, right| left.world_id.cmp(&right.world_id));
        for deployment in ordered_deployments {
            self.promote_world_deployment(&mut transaction, deployment)
                .await?;
        }
        finish_promotion(&mut transaction, submission_id, digest).await?;
        transaction.commit().await?;
        Ok(())
    }

    async fn promote_world_deployment(
        &self,
        transaction: &mut PgTransaction<'_>,
        deployment: &DeploymentPlan,
    ) -> Result<(), ControlPlaneError> {
        sqlx::query(LOCK_WORLD_DEPLOYMENTS)
            .bind(&deployment.world_id)
            .execute(&mut **transaction)
            .await?;

        // The catalog may have moved since this candidate was published.
        // Recheck inside the promotion transaction: a failure here rolls the
        // whole promotion back, and the previous revision stays active.
        preflight_deployment_transforms(transaction, deployment).await?;

        if let Some(active_id) = sqlx::query_scalar::<_, Uuid>(SELECT_ACTIVE_DEPLOYMENT_FOR_WORLD)
            .bind(&deployment.world_id)
            .fetch_optional(&mut **transaction)
            .await?
        {
            sqlx::query(DRAIN_ACTIVE_DEPLOYMENT)
                .bind(active_id)
                .execute(&mut **transaction)
                .await?;
        }

        let promoted = sqlx::query(PROMOTE_CANDIDATE_DEPLOYMENT)
            .bind(deployment.deployment_id)
            .execute(&mut **transaction)
            .await?;
        if promoted.rows_affected() != 1 {
            return Err(ControlPlaneError::Invalid(format!(
                "candidate deployment `{}` for world `{}` is not promotable",
                deployment.deployment_id, deployment.world_id
            )));
        }

        activate_system_plans(transaction, deployment).await?;
        Ok(())
    }

    /// Aborts every candidate revision named in `deployments`: never touches
    /// the world's current active revision, removes the candidate's runtime
    /// resources, and leaves the candidate row as a permanent `failed`
    /// record rather than deleting it. With no actuator nothing was started,
    /// so there is nothing to clean up.
    pub async fn abort_manifest_deployments(
        &self,
        submission_id: Uuid,
        digest: &str,
        actuator: Option<&dyn RuntimeActuator>,
        deployments: &[DeploymentPlan],
        reason: &str,
    ) -> Result<(), ControlPlaneError> {
        for deployment in deployments {
            sqlx::query(ABORT_CANDIDATE_DEPLOYMENT)
                .bind(deployment.deployment_id)
                .bind(reason)
                .execute(&self.pool)
                .await?;

            let cleanup = match actuator {
                Some(actuator) => actuator.cleanup(deployment).await.map(|_| ()),
                None => Ok(()),
            };
            match cleanup {
                Ok(()) => {
                    sqlx::query(STOP_DEPLOYMENT_WORKERS)
                        .bind(deployment.deployment_id)
                        .execute(&self.pool)
                        .await?;
                    sqlx::query(DELETE_DEPLOYMENT_RUNTIME_INSTANCES)
                        .bind(deployment.deployment_id)
                        .execute(&self.pool)
                        .await?;
                    sqlx::query(FINISH_ABORT_CANDIDATE_DEPLOYMENT)
                        .bind(deployment.deployment_id)
                        .execute(&self.pool)
                        .await?;
                }
                Err(error) => {
                    let err_str = error.to_string();
                    tracing::warn!(
                        deployment_id = %deployment.deployment_id,
                        error = %err_str,
                        "failed to clean up aborted candidate's runtime resources"
                    );
                    sqlx::query(RECORD_ABORT_CLEANUP_FAILURE)
                        .bind(deployment.deployment_id)
                        .bind(&err_str)
                        .execute(&self.pool)
                        .await?;
                }
            }
        }

        sqlx::query(FAIL_MANIFEST_DEPLOYMENT)
            .bind(digest)
            .execute(&self.pool)
            .await?;
        sqlx::query(REJECT_SUBMISSION)
            .bind(submission_id)
            .bind(serde_json::json!({"phase": "activation", "message": reason}))
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn fail_manifest_deployment(
        &self,
        submission_id: Uuid,
        digest: &str,
        error: &str,
    ) -> Result<(), ControlPlaneError> {
        let mut transaction = self.pool.begin().await?;
        sqlx::query(FAIL_MANIFEST_DEPLOYMENT)
            .bind(digest)
            .execute(&mut *transaction)
            .await?;
        sqlx::query(REJECT_SUBMISSION)
            .bind(submission_id)
            .bind(serde_json::json!({"phase":"deployment", "message":error}))
            .execute(&mut *transaction)
            .await?;
        transaction.commit().await?;
        Ok(())
    }
}

async fn insert_topology(
    transaction: &mut PgTransaction<'_>,
    digest: &str,
    system: &str,
    graph: crate::proto::domain::Topology,
) -> Result<(), ControlPlaneError> {
    for node in graph.nodes {
        sqlx::query(INSERT_NODE)
            .bind(digest)
            .bind(node.id)
            .bind(node.kind)
            .bind(system)
            .bind(sqlx::types::Json(node.detail))
            .execute(&mut **transaction)
            .await?;
    }
    for edge in graph.edges {
        sqlx::query(INSERT_EDGE)
            .bind(digest)
            .bind(system)
            .bind(edge.contract)
            .bind(edge.producer)
            .bind(edge.consumer)
            .execute(&mut **transaction)
            .await?;
    }
    for owner in graph.resources {
        sqlx::query(INSERT_RESOURCE_OWNER)
            .bind(digest)
            .bind(system)
            .bind(owner.resource)
            .bind(owner.owner_id)
            .bind(owner.owner_kind)
            .execute(&mut **transaction)
            .await?;
    }
    Ok(())
}
