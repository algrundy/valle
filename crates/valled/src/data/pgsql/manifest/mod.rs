mod aux;

use sqlx::PgTransaction;
use uuid::Uuid;
use valang::ValangManifest;

use crate::{
    data::pgsql::{
        manifest::aux::{finish_activation, validate_deployments},
        pgpieces::{deploy::insert_world_deployment, system_plans::activate_system_plans},
        postgres::PostgresRepository,
        queries::{
            insert::{
                INSERT_EDGE, INSERT_MANIFEST, INSERT_MANIFEST_SYSTEM, INSERT_NODE,
                INSERT_RESOURCE_OWNER,
            },
            update::{FAIL_MANIFEST_DEPLOYMENT, REJECT_SUBMISSION},
        },
    },
    deploy::graph::topology,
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

    pub async fn activate_manifest(
        &self,
        submission: &ValangSubmission,
        digest: &str,
        manifest: &ValangManifest,
        deployments: &[DeploymentPlan],
    ) -> Result<(), ControlPlaneError> {
        validate_deployments(digest, manifest, deployments)?;
        let mut transaction = self.pool.begin().await?;
        for world in &manifest.worlds {
            let graph = topology(manifest, world)?;
            insert_topology(&mut transaction, digest, &world.id, graph).await?;
        }
        // `insert_world_deployment` takes a world-scoped advisory lock. A
        // stable order prevents two multi-world submissions from taking the
        // same locks in opposite order and deadlocking.
        let mut ordered_deployments = deployments.iter().collect::<Vec<_>>();
        ordered_deployments.sort_by(|left, right| left.world_id.cmp(&right.world_id));
        for deployment in ordered_deployments {
            insert_world_deployment(&mut transaction, submission, digest, deployment).await?;
            activate_system_plans(&mut transaction, deployment).await?;
        }
        finish_activation(&mut transaction, submission.id, digest).await?;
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
