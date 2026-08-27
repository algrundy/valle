use std::collections::BTreeSet;

use sqlx::PgTransaction;
use uuid::Uuid;
use valang::ValangManifest;

use crate::{
    data::pgsql::{
        component_plans::activate_system_plans, deploy::insert_world_deployment,
        postgres::PostgresRepository, sql,
    },
    deploy::{deploy_config::DeploymentPlan, graph::topology},
    proto::{domain::VirlangSubmission, error::ControlPlaneError},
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
        sqlx::query(sql::INSERT_MANIFEST)
            .bind(&record.digest)
            .bind(&record.source_digest)
            .bind(record.source_size)
            .bind(record.bytes.len() as i64)
            .bind(sqlx::types::Json(manifest))
            .bind(&record.bytes)
            .execute(&mut *transaction)
            .await?;
        for (ordinal, system_id) in record.system_ids.iter().enumerate() {
            sqlx::query(sql::INSERT_MANIFEST_SYSTEM)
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
        submission: &VirlangSubmission,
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
        for deployment in deployments {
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
    system: &str,
    graph: crate::proto::domain::Topology,
) -> Result<(), ControlPlaneError> {
    for node in graph.nodes {
        sqlx::query(sql::INSERT_NODE)
            .bind(digest)
            .bind(node.id)
            .bind(node.kind)
            .bind(system)
            .bind(sqlx::types::Json(node.detail))
            .execute(&mut **transaction)
            .await?;
    }
    for edge in graph.edges {
        sqlx::query(sql::INSERT_EDGE)
            .bind(digest)
            .bind(system)
            .bind(edge.contract)
            .bind(edge.producer)
            .bind(edge.consumer)
            .execute(&mut **transaction)
            .await?;
    }
    for owner in graph.resources {
        sqlx::query(sql::INSERT_RESOURCE_OWNER)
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

fn validate_deployments(
    digest: &str,
    manifest: &ValangManifest,
    deployments: &[DeploymentPlan],
) -> Result<(), ControlPlaneError> {
    let expected = manifest
        .worlds
        .iter()
        .map(|world| world.id.as_str())
        .collect::<BTreeSet<_>>();
    if expected.is_empty() {
        return Err(ControlPlaneError::Invalid(
            "source contains no world".into(),
        ));
    }

    let mut actual = BTreeSet::new();
    for deployment in deployments {
        if deployment.manifest_digest != digest {
            return Err(ControlPlaneError::Invalid(format!(
                "deployment for world `{}` references the wrong manifest",
                deployment.world_id
            )));
        }
        if !expected.contains(deployment.world_id.as_str()) {
            return Err(ControlPlaneError::Invalid(format!(
                "deployment references unknown world `{}`",
                deployment.world_id
            )));
        }
        if !actual.insert(deployment.world_id.as_str()) {
            return Err(ControlPlaneError::Invalid(format!(
                "duplicate deployment for world `{}`",
                deployment.world_id
            )));
        }
        if deployment
            .runners
            .iter()
            .any(|runner| runner.plan.system_id != deployment.world_id)
        {
            return Err(ControlPlaneError::Invalid(format!(
                "deployment for world `{}` contains a foreign runner",
                deployment.world_id
            )));
        }
    }
    if actual != expected {
        return Err(ControlPlaneError::Invalid(
            "deployments do not cover every manifest world".into(),
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use valang::{CompileOptions, LanguageProfile};

    use super::validate_deployments;
    use crate::deploy::{deploy_config::DeploymentConfig, planner};

    #[test]
    fn activation_requires_exactly_one_deployment_per_world() -> anyhow::Result<()> {
        let source = r#"
component shared {
 version: 1.0.0
 schema: valle:shared@1
}
system alpha {
 version: 1.0.0
 implements: valle:alpha@1.0.0
 all: [shared]
 reads: [shared]
 writes: [shared]
}
system beta {
 version: 1.0.0
 implements: valle:beta@1.0.0
 all: [shared]
 reads: [shared]
 writes: [shared]
}
world alpha-world {
 version: 1.0.0
 systems: [alpha@1.0.0]
}
world beta-world {
 version: 1.0.0
 systems: [beta@1.0.0]
}
"#;
        let manifest = valang::compile(source, CompileOptions::system(LanguageProfile::valle))?;
        let config = DeploymentConfig {
            worker_image: "vworker:test".into(),
            plan_bucket: "plans".into(),
            minio_endpoint: "http://unused".into(),
            minio_region: "us-east-1".into(),
            minio_access_key: "development".into(),
            minio_secret_key: "development".into(),
            minio_allow_http: true,
        };
        let deployments = planner::compile("digest", &manifest, &config)?;

        validate_deployments("digest", &manifest, &deployments)?;
        assert!(validate_deployments("digest", &manifest, &deployments[..1]).is_err());
        assert!(validate_deployments("wrong", &manifest, &deployments).is_err());
        Ok(())
    }
}
