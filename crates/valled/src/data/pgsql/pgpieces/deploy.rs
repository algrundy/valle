use sqlx::PgTransaction;
use uuid::Uuid;

use crate::{
    data::pgsql::queries::{
        insert::{INSERT_DEPLOYMENT_WORKER, INSERT_SYSTEM_DEPLOYMENT},
        select::{LOCK_WORLD_DEPLOYMENTS, SELECT_NEXT_DEPLOYMENT_REVISION},
    },
    proto::{deploy::DeploymentPlan, domain::ValangSubmission, error::ControlPlaneError},
};

struct DeploymentRunnerRow<'a> {
    id: &'a str,
    kind: &'a str,
    minimum_replicas: i32,
    baseline_replicas: i32,
    maximum_replicas: i32,
    desired_replicas: i32,
    input_subject: Option<&'a str>,
    output_subject: Option<&'a str>,
    plan_bucket: Option<&'a str>,
    plan_key: Option<&'a str>,
    plan_digest: Option<&'a str>,
}

pub async fn insert_candidate_deployment(
    transaction: &mut PgTransaction<'_>,
    submission: &ValangSubmission,
    digest: &str,
    deployment: &DeploymentPlan,
    rollback_of: Option<Uuid>,
) -> Result<(), ControlPlaneError> {
    // Serialize revision allocation for this world. This also protects
    // concurrent first deployments, when there is no existing deployment row
    // for PostgreSQL to lock.
    sqlx::query(LOCK_WORLD_DEPLOYMENTS)
        .bind(&deployment.world_id)
        .execute(&mut **transaction)
        .await?;

    let revision = sqlx::query_scalar::<_, i64>(SELECT_NEXT_DEPLOYMENT_REVISION)
        .bind(&deployment.world_id)
        .fetch_one(&mut **transaction)
        .await?;

    // The new revision is inserted as a candidate; it does not touch the
    // current active revision for this world. `one_candidate_deployment_per_world`
    // rejects a second concurrent candidate for the same world, and
    // promotion (not insertion) is what later transitions the previous
    // active revision to draining.
    sqlx::query(INSERT_SYSTEM_DEPLOYMENT)
        .bind(deployment.deployment_id)
        .bind(digest)
        .bind(&deployment.world_id)
        .bind(submission.tenant_id.as_deref().unwrap_or("system"))
        .bind(sqlx::types::Json(deployment))
        .bind(revision)
        .bind(rollback_of)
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
                kind: "system_runner",
                minimum_replicas: runner.replicas.minimum()? as i32,
                baseline_replicas: runner.replicas.baseline as i32,
                maximum_replicas: runner.replicas.maximum()? as i32,
                desired_replicas: runner.replicas.baseline as i32,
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
        .bind(runner.baseline_replicas)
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
