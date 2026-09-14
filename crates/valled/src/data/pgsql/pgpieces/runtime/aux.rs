use chrono::{DateTime, Utc};
use uuid::Uuid;
use valle_core::runtime_status::RuntimeEventKind;

use crate::{
    data::pgsql::queries::{
        select::{
            SELECT_LATEST_FAILED_OBSERVATION_ERROR, SELECT_RUNNER_OBSERVATION_COUNTS,
            SELECT_RUNNER_STATUSES_FOR_DEPLOYMENT,
        },
        update::{SET_DEPLOYMENT_RUNTIME_STATUS, SET_RUNNER_RUNTIME_STATUS},
    },
    proto::error::ControlPlaneError,
};

pub async fn recompute_runner_status(
    transaction: &mut sqlx::PgTransaction<'_>,
    deployment_id: Uuid,
    runner_id: &str,
    desired_replicas: i32,
) -> Result<String, ControlPlaneError> {
    let counts = sqlx::query_as::<_, (String, i64)>(SELECT_RUNNER_OBSERVATION_COUNTS)
        .bind(deployment_id)
        .bind(runner_id)
        .fetch_all(&mut **transaction)
        .await?;
    let mut healthy = 0i64;
    let mut starting = 0i64;
    let mut failed = 0i64;
    for (status, count) in counts {
        match status.as_str() {
            "healthy" => healthy = count,
            "starting" => starting = count,
            "failed" => failed = count,
            _ => {}
        }
    }

    let status = if desired_replicas == 0 || healthy >= desired_replicas as i64 {
        "healthy"
    } else if failed > 0 {
        "failed"
    } else {
        // Either genuinely still starting, or converging with no signal
        // yet: both cases are "not yet healthy, not yet failed".
        let _ = starting;
        "starting"
    };

    let last_error = if status == "failed" {
        sqlx::query_scalar::<_, String>(SELECT_LATEST_FAILED_OBSERVATION_ERROR)
            .bind(deployment_id)
            .bind(runner_id)
            .fetch_optional(&mut **transaction)
            .await?
    } else {
        None
    };

    sqlx::query(SET_RUNNER_RUNTIME_STATUS)
        .bind(deployment_id)
        .bind(runner_id)
        .bind(status)
        .bind(&last_error)
        .execute(&mut **transaction)
        .await?;
    Ok(status.to_string())
}

pub async fn recompute_deployment_status(
    transaction: &mut sqlx::PgTransaction<'_>,
    deployment_id: Uuid,
) -> Result<String, ControlPlaneError> {
    let runners = sqlx::query_as::<_, (String, i32)>(SELECT_RUNNER_STATUSES_FOR_DEPLOYMENT)
        .bind(deployment_id)
        .fetch_all(&mut **transaction)
        .await?;
    // A runner with zero desired replicas is trivially healthy and must
    // never block deployment aggregation, even if its `deployment_workers`
    // row was never revisited by an event (it never receives one: there is
    // nothing running to report in).
    let status = if runners
        .iter()
        .any(|(status, desired)| *desired > 0 && status == "failed")
    {
        "failed"
    } else if runners
        .iter()
        .any(|(status, desired)| *desired > 0 && status == "starting")
    {
        "starting"
    } else {
        "healthy"
    };
    sqlx::query(SET_DEPLOYMENT_RUNTIME_STATUS)
        .bind(deployment_id)
        .bind(status)
        .execute(&mut **transaction)
        .await?;
    Ok(status.to_string())
}

pub fn instance_status_for_event(event: &RuntimeEventKind) -> (&'static str, Option<String>) {
    match event {
        RuntimeEventKind::Started => ("starting", None),
        RuntimeEventKind::Ready => ("healthy", None),
        RuntimeEventKind::Heartbeat => ("healthy", None),
        RuntimeEventKind::Stopping => ("stopping", None),
        RuntimeEventKind::Stopped => ("stopped", None),
        RuntimeEventKind::Failed { reason, .. } => ("failed", Some(reason.clone())),
    }
}

pub fn unix_ms_to_datetime(unix_ms: u64) -> Result<DateTime<Utc>, ControlPlaneError> {
    DateTime::<Utc>::from_timestamp_millis(unix_ms as i64)
        .ok_or_else(|| ControlPlaneError::Invalid("runtime event timestamp out of range".into()))
}
