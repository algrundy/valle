use sqlx::PgTransaction;
use uuid::Uuid;
use virlang::VirlangManifest;

use crate::{
    data::pgsql::{
        component_plans::activate_component_plans, deploy::insert_system_deployment,
        postgres::PostgresRepository, sql,
    },
    deploy::{deploy_config::DeploymentPlan, graph::topology},
    proto::{domain::VirlangSubmission, error::ControlPlaneError},
};

struct ManifestRecord<'a> {
    digest: String,
    subsystem_id: &'a str,
    source_digest: String,
    source_size: i64,
    bytes: Vec<u8>,
}

impl<'a> ManifestRecord<'a> {
    fn new(source: &str, manifest: &'a VirlangManifest) -> Result<Self, ControlPlaneError> {
        let bytes = serde_json::to_vec(manifest)?;
        Ok(Self {
            digest: blake3::hash(&bytes).to_hex().to_string(),
            subsystem_id: subsystem_id(manifest)?,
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
        manifest: &VirlangManifest,
    ) -> Result<String, ControlPlaneError> {
        let record = ManifestRecord::new(source, manifest)?;
        sqlx::query(sql::INSERT_MANIFEST)
            .bind(&record.digest)
            .bind(record.subsystem_id)
            .bind(&record.source_digest)
            .bind(record.source_size)
            .bind(record.bytes.len() as i64)
            .bind(sqlx::types::Json(manifest))
            .bind(&record.bytes)
            .execute(&self.pool)
            .await?;
        Ok(record.digest)
    }

    pub async fn activate_manifest(
        &self,
        submission: &VirlangSubmission,
        digest: &str,
        manifest: &VirlangManifest,
        deployment: &DeploymentPlan,
    ) -> Result<(), ControlPlaneError> {
        let subsystem = subsystem_id(manifest)?;
        let graph = topology(manifest)?;
        let mut transaction = self.pool.begin().await?;
        insert_topology(&mut transaction, digest, subsystem, graph).await?;
        insert_system_deployment(&mut transaction, submission, digest, deployment).await?;
        activate_component_plans(&mut transaction, deployment).await?;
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
}

async fn insert_topology(
    transaction: &mut PgTransaction<'_>,
    digest: &str,
    subsystem: &str,
    graph: crate::proto::domain::Topology,
) -> Result<(), ControlPlaneError> {
    for node in graph.nodes {
        sqlx::query(sql::INSERT_NODE)
            .bind(digest)
            .bind(node.id)
            .bind(node.kind)
            .bind(subsystem)
            .bind(sqlx::types::Json(node.detail))
            .execute(&mut **transaction)
            .await?;
    }
    for edge in graph.edges {
        sqlx::query(sql::INSERT_EDGE)
            .bind(digest)
            .bind(edge.contract)
            .bind(edge.producer)
            .bind(edge.consumer)
            .execute(&mut **transaction)
            .await?;
    }
    for owner in graph.resources {
        sqlx::query(sql::INSERT_RESOURCE_OWNER)
            .bind(digest)
            .bind(owner.resource)
            .bind(owner.owner_id)
            .bind(owner.owner_kind)
            .execute(&mut **transaction)
            .await?;
    }
    Ok(())
}

async fn finish_activation(
    transaction: &mut PgTransaction<'_>,
    submission_id: Uuid,
    digest: &str,
) -> Result<(), ControlPlaneError> {
    sqlx::query(sql::ACTIVATE_MANIFEST)
        .bind(digest)
        .execute(&mut **transaction)
        .await?;
    sqlx::query(sql::COMPLETE_SUBMISSION)
        .bind(submission_id)
        .bind(digest)
        .execute(&mut **transaction)
        .await?;
    Ok(())
}

pub fn subsystem_id(manifest: &VirlangManifest) -> Result<&str, ControlPlaneError> {
    manifest
        .subsystems
        .first()
        .map(|subsystem| subsystem.id.as_str())
        .ok_or_else(|| ControlPlaneError::Invalid("source contains no subsystem".into()))
}
