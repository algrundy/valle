use sqlx::PgTransaction;
use uuid::Uuid;

use crate::{
    data::pgsql::sql,
    deploy::deploy_config::DeploymentPlan,
    proto::{domain::VirlangSubmission, error::ControlPlaneError},
};

#[derive(Clone, Copy)]
enum DeploymentWorkerStatus {
    Planned,
    Retained,
}

impl DeploymentWorkerStatus {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Planned => "planned",
            Self::Retained => "retained",
        }
    }
}

struct DeploymentWorkerRow<'a> {
    id: &'a str,
    kind: &'a str,
    minimum_replicas: i32,
    maximum_replicas: i32,
    desired_replicas: i32,
    input_subject: Option<&'a str>,
    output_subject: Option<&'a str>,
    plan_bucket: Option<&'a str>,
    plan_key: Option<&'a str>,
    plan_digest: Option<&'a str>,
    status: DeploymentWorkerStatus,
}

pub async fn insert_system_deployment(
    transaction: &mut PgTransaction<'_>,
    submission: &VirlangSubmission,
    digest: &str,
    deployment: &DeploymentPlan,
) -> Result<(), ControlPlaneError> {
    sqlx::query(sql::INSERT_SYSTEM_DEPLOYMENT)
        .bind(deployment.deployment_id)
        .bind(digest)
        .bind(submission.tenant_id.as_deref().unwrap_or("system"))
        .execute(&mut **transaction)
        .await?;

    for tram in &deployment.trams {
        let (input_subject, output_subject) = subjects(&tram.plan)?;
        insert_worker(
            transaction,
            deployment.deployment_id,
            digest,
            DeploymentWorkerRow {
                id: &tram.plan.tram_id,
                kind: "tram",
                minimum_replicas: tram.plan.worker.minimum_replicas as i32,
                maximum_replicas: tram.plan.worker.maximum_replicas as i32,
                desired_replicas: tram.desired_replicas as i32,
                input_subject: Some(input_subject),
                output_subject: Some(output_subject),
                plan_bucket: Some(tram.object.bucket()),
                plan_key: Some(tram.object.object_key()),
                plan_digest: Some(tram.object.digest().hex()),
                status: DeploymentWorkerStatus::Planned,
            },
        )
        .await?;
    }

    for service in &deployment.services {
        insert_worker(
            transaction,
            deployment.deployment_id,
            digest,
            DeploymentWorkerRow {
                id: &service.id,
                kind: service.component_type.folder().trim_end_matches('s'),
                minimum_replicas: service.minimum_replicas as i32,
                maximum_replicas: service.maximum_replicas as i32,
                desired_replicas: 0,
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

async fn insert_worker(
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
        .bind(worker.desired_replicas)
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

fn subjects(plan: &virgil_core::plans::TramPlan) -> Result<(&str, &str), ControlPlaneError> {
    use virgil_core::plans::{InputTransport, OutputTransport};
    let input = match &plan.transport.input {
        InputTransport::Nats { subject, .. } => subject,
        InputTransport::Local => {
            return Err(ControlPlaneError::Invalid(
                "deployed tram cannot use local input".into(),
            ));
        }
    };
    let output = match &plan.transport.output {
        OutputTransport::Nats { subject } => subject,
        OutputTransport::Stdout => {
            return Err(ControlPlaneError::Invalid(
                "deployed tram cannot use stdout output".into(),
            ));
        }
    };
    Ok((input, output))
}
