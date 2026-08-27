use uuid::Uuid;
use valle_core::{jobs::Job, plans::TramPlan, releases::ComponentRelease};

use crate::proto::{domain::ScheduleRequest, error::ControlPlaneError};

pub fn validate_subject_segment(label: &str, value: &str) -> Result<(), ControlPlaneError> {
    if value.is_empty()
        || !value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
    {
        return Err(ControlPlaneError::Invalid(format!(
            "{label} is unsafe for routing"
        )));
    }
    Ok(())
}

/// The pure scheduling decision, isolated from Postgres I/O so it can be
/// exercised directly: given the trusted active component runtime plan and a resolved
/// release, this is the only place a `Job` gets built. `ScheduleRequest`
/// carries no capability or limit fields at all, so nothing here can read
/// authority from the caller — it comes entirely from `component_plan`.
pub fn build_authorized_job(
    component_plan: &TramPlan,
    request: &ScheduleRequest,
    dispatch_id: Uuid,
    release: &ComponentRelease,
) -> Result<Job, ControlPlaneError> {
    release
        .validate()
        .map_err(|error| ControlPlaneError::Invalid(error.to_string()))?;

    let binding = component_plan
        .binding(&request.system_id)
        .map_err(|error| ControlPlaneError::Invalid(error.to_string()))?;

    // Defense in depth: the worker is the authoritative enforcer of this
    // same check at invoke time, against its own pinned plan.
    binding
        .authorize_descriptor(&release.descriptor)
        .map_err(|error| ControlPlaneError::Invalid(error.to_string()))?;

    let job = Job {
        schema_version: 2,
        id: dispatch_id.to_string(),
        idempotency_key: request.idempotency_key.clone(),
        execution: request.execution.clone(),
        binding_id: binding.id.clone(),
        descriptor_ref: release.descriptor_ref.clone(),
        inputs: request.inputs.clone(),
        attempt: 0,
    };

    job.validate()
        .map_err(|error| ControlPlaneError::Invalid(error.to_string()))?;

    Ok(job)
}
