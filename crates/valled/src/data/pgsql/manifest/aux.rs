use std::collections::BTreeSet;

use chrono::{DateTime, Utc};
use sqlx::PgTransaction;
use uuid::Uuid;
use valang::ValangManifest;

use crate::{
    data::pgsql::queries::update::{
        ACTIVATE_MANIFEST, COMPLETE_SUBMISSION, MARK_SUBMISSION_DEPLOYING,
    },
    proto::{deploy::DeploymentPlan, error::ControlPlaneError},
};

/// Marks a submission `deploying`: its plans are published and its
/// candidate rows are staged, but nothing has yet proven healthy enough to
/// take over routing. `claimed_until` is extended past the normal
/// compilation lease so the submission-claim reclaim sweep cannot race a
/// live stage/actuate/verify/promote attempt.
pub async fn mark_submission_deploying(
    transaction: &mut PgTransaction<'_>,
    submission_id: Uuid,
    digest: &str,
    claimed_until: DateTime<Utc>,
) -> Result<(), ControlPlaneError> {
    sqlx::query(MARK_SUBMISSION_DEPLOYING)
        .bind(submission_id)
        .bind(digest)
        .bind(claimed_until)
        .execute(&mut **transaction)
        .await?;
    Ok(())
}

/// Completes activation once every candidate in a manifest has been
/// promoted: flips the manifest active and the submission compiled.
pub async fn finish_promotion(
    transaction: &mut PgTransaction<'_>,
    submission_id: Uuid,
    digest: &str,
) -> Result<(), ControlPlaneError> {
    sqlx::query(ACTIVATE_MANIFEST)
        .bind(digest)
        .execute(&mut **transaction)
        .await?;

    sqlx::query(COMPLETE_SUBMISSION)
        .bind(submission_id)
        .bind(digest)
        .execute(&mut **transaction)
        .await?;

    Ok(())
}

pub fn validate_deployments(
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
