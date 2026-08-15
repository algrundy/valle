use sqlx::PgTransaction;
use uuid::Uuid;

use crate::{
    data::pgsql::sql,
    deploy::deploy_config::DeploymentPlan,
    proto::{domain::VirlangSubmission, error::ControlPlaneError},
};

struct DeploymentTramRow<'a> {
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

pub async fn insert_system_deployment(
    transaction: &mut PgTransaction<'_>,
    submission: &VirlangSubmission,
    digest: &str,
    deployment: &DeploymentPlan,
) -> Result<(), ControlPlaneError> {
    sqlx::query(sql::INSERT_SYSTEM_DEPLOYMENT)
        .bind(deployment.deployment_id)
        .bind(digest)
        .bind(&deployment.subsystem_id)
        .bind(submission.tenant_id.as_deref().unwrap_or("system"))
        .execute(&mut **transaction)
        .await?;

    for tram in &deployment.trams {
        let (input_subject, output_subject) = subjects(&tram.plan)?;
        insert_tram(
            transaction,
            deployment.deployment_id,
            digest,
            DeploymentTramRow {
                id: &tram.plan.tram_id,
                kind: "tram",
                minimum_replicas: tram.minimum_replicas as i32,
                maximum_replicas: tram.maximum_replicas as i32,
                desired_replicas: tram.desired_replicas as i32,
                input_subject: Some(input_subject),
                output_subject: Some(output_subject),
                plan_bucket: Some(tram.object.bucket()),
                plan_key: Some(tram.object.object_key()),
                plan_digest: Some(tram.object.digest().hex()),
            },
        )
        .await?;
    }

    Ok(())
}

async fn insert_tram(
    transaction: &mut PgTransaction<'_>,
    deployment_id: Uuid,
    digest: &str,
    tram: DeploymentTramRow<'_>,
) -> Result<(), ControlPlaneError> {
    sqlx::query(sql::INSERT_DEPLOYMENT_WORKER)
        .bind(deployment_id)
        .bind(digest)
        .bind(tram.id)
        .bind(tram.kind)
        .bind(tram.minimum_replicas)
        .bind(tram.maximum_replicas)
        .bind(tram.desired_replicas)
        .bind(tram.input_subject)
        .bind(tram.output_subject)
        .bind(tram.plan_bucket)
        .bind(tram.plan_key)
        .bind(tram.plan_digest)
        .bind("planned")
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
