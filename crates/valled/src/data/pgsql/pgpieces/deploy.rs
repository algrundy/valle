use sqlx::PgTransaction;
use uuid::Uuid;

use crate::{
    data::pgsql::queries::insert::{INSERT_DEPLOYMENT_WORKER, INSERT_SYSTEM_DEPLOYMENT},
    proto::{deploy::DeploymentPlan, domain::ValangSubmission, error::ControlPlaneError},
};

struct DeploymentRunnerRow<'a> {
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
}

pub async fn insert_world_deployment(
    transaction: &mut PgTransaction<'_>,
    submission: &ValangSubmission,
    digest: &str,
    deployment: &DeploymentPlan,
) -> Result<(), ControlPlaneError> {
    sqlx::query(INSERT_SYSTEM_DEPLOYMENT)
        .bind(deployment.deployment_id)
        .bind(digest)
        .bind(&deployment.world_id)
        .bind(submission.tenant_id.as_deref().unwrap_or("system"))
        .execute(&mut **transaction)
        .await?;

    for runner in &deployment.runners {
        let (input_subject, output_subject) = subjects(&runner.plan)?;
        insert_runner(
            transaction,
            deployment.deployment_id,
            digest,
            DeploymentRunnerRow {
                id: &runner.plan.tram_id,
                kind: "ecs_system_runner",
                minimum_replicas: runner.minimum_replicas as i32,
                maximum_replicas: runner.maximum_replicas as i32,
                desired_replicas: runner.desired_replicas as i32,
                input_subject: Some(input_subject),
                output_subject: Some(output_subject),
                plan_bucket: Some(runner.object.bucket()),
                plan_key: Some(runner.object.object_key()),
                plan_digest: Some(runner.object.digest().hex()),
            },
        )
        .await?;
    }

    Ok(())
}

async fn insert_runner(
    transaction: &mut PgTransaction<'_>,
    deployment_id: Uuid,
    digest: &str,
    runner: DeploymentRunnerRow<'_>,
) -> Result<(), ControlPlaneError> {
    sqlx::query(INSERT_DEPLOYMENT_WORKER)
        .bind(deployment_id)
        .bind(digest)
        .bind(runner.id)
        .bind(runner.kind)
        .bind(runner.minimum_replicas)
        .bind(runner.maximum_replicas)
        .bind(runner.desired_replicas)
        .bind(runner.input_subject)
        .bind(runner.output_subject)
        .bind(runner.plan_bucket)
        .bind(runner.plan_key)
        .bind(runner.plan_digest)
        .bind("planned")
        .execute(&mut **transaction)
        .await?;
    Ok(())
}

fn subjects(plan: &valle_core::plans::SystemRunnerPlan) -> Result<(&str, &str), ControlPlaneError> {
    use valle_core::plans::{InputTransport, OutputTransport};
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
