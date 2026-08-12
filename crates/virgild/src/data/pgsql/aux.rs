use sqlx::PgTransaction;
use uuid::Uuid;
use virlang::{ManifestDeclaration, VirlangManifest};

use crate::{
    data::pgsql::{
        deploy::{DeploymentWorkerRow, DeploymentWorkerStatus},
        sql,
    },
    deploy::deploy_config::DeploymentReceipt,
    proto::{domain::VirlangSubmission, error::ControlPlaneError},
};

pub async fn insert_deployment_worker(
    transaction: &mut PgTransaction<'_>,
    deployment_id: Uuid,
    digest: &str,
    worker: DeploymentWorkerRow<'_>,
) -> Result<(), ControlPlaneError> {
    sqlx::query(sql::INSERT_DEPLOYMENT_WORKER)
        .bind(deployment_id)
        .bind(digest)
        .bind(worker.id)
        .bind(worker.kind)
        .bind(worker.minimum_replicas)
        .bind(worker.maximum_replicas)
        .bind(0_i32)
        .bind(worker.input_subject)
        .bind(worker.output_subject)
        .bind(worker.plan_bucket)
        .bind(worker.plan_key)
        .bind(worker.plan_digest)
        .bind(worker.status.as_str())
        .execute(&mut **transaction)
        .await?;
    Ok(())
}

pub async fn insert_system_deployment(
    transaction: &mut PgTransaction<'_>,
    submission: &VirlangSubmission,
    digest: &str,
    receipt: &DeploymentReceipt,
) -> Result<(), ControlPlaneError> {
    sqlx::query(sql::INSERT_SYSTEM_DEPLOYMENT)
        .bind(receipt.deployment_id)
        .bind(digest)
        .bind(submission.tenant_id.as_deref().unwrap_or("system"))
        .execute(&mut **transaction)
        .await?;

    for worker in &receipt.workers {
        insert_deployment_worker(
            transaction,
            receipt.deployment_id,
            digest,
            DeploymentWorkerRow {
                id: worker.worker_id.as_str(),
                kind: worker.worker_kind.as_str(),
                minimum_replicas: worker.minimum_replicas as i32,
                maximum_replicas: worker.maximum_replicas as i32,
                input_subject: Some(worker.input_subject.as_str()),
                output_subject: Some(worker.output_subject.as_str()),
                plan_bucket: Some(worker.plan_bucket.as_str()),
                plan_key: Some(worker.plan_key.as_str()),
                plan_digest: Some(worker.plan_digest.as_str()),
                status: DeploymentWorkerStatus::Planned,
            },
        )
        .await?;

        for instance in &worker.instances {
            sqlx::query(sql::INSERT_DEPLOYMENT_INSTANCE)
                .bind(receipt.deployment_id)
                .bind(&worker.worker_id)
                .bind(instance.replica as i32)
                .bind(&instance.container_id)
                .bind(&instance.container_name)
                .bind(&instance.status)
                .execute(&mut **transaction)
                .await?;
        }
    }

    for role in &receipt.retained_roles {
        insert_deployment_worker(
            transaction,
            receipt.deployment_id,
            digest,
            DeploymentWorkerRow {
                id: role.id.as_str(),
                kind: role.kind.as_str(),
                minimum_replicas: role.minimum_replicas as i32,
                maximum_replicas: role.maximum_replicas as i32,
                input_subject: None,
                output_subject: None,
                plan_bucket: None,
                plan_key: None,
                plan_digest: None,
                status: DeploymentWorkerStatus::Retained,
            },
        )
        .await?;
    }

    Ok(())
}

pub async fn finish_manifest_activation(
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
        .declarations
        .iter()
        .find_map(|declaration| match declaration {
            ManifestDeclaration::Subsystem(value) => Some(value.id.as_str()),
            _ => None,
        })
        .ok_or_else(|| ControlPlaneError::Invalid("source contains no subsystem".into()))
}
