use uuid::Uuid;
use valle_core::{jobs::Job, plans::TramPlan};

use crate::proto::{domain::{ComponentRelease, ScheduleRequest}, error::ControlPlaneError};

pub fn validate_release(release: &ComponentRelease) -> Result<(), ControlPlaneError> {
    validate_release_label("component ID", &release.component_id)?;
    validate_release_label("version", &release.version)?;
    if release.component_id != release.descriptor.component_id.as_str()
        || release.version != release.descriptor.version.as_str()
    {
        return Err(ControlPlaneError::Invalid(
            "release identity does not match its descriptor".to_owned(),
        ));
    }
    release
        .descriptor_ref
        .validate()
        .map_err(|error| ControlPlaneError::Invalid(error.to_string()))?;
    release
        .descriptor
        .validate()
        .map_err(|error| ControlPlaneError::Invalid(error.to_string()))?;
    Ok(())
}

pub fn validate_release_label(label: &str, value: &str) -> Result<(), ControlPlaneError> {
    if value.is_empty()
        || !value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-' | b'_'))
    {
        return Err(ControlPlaneError::Invalid(format!(
            "{label} is unsafe for catalog storage"
        )));
    }
    Ok(())
}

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
    let binding = component_plan
        .binding(&request.system_id)
        .map_err(|error| ControlPlaneError::Invalid(error.to_string()))?;

    if release.component_id != release.descriptor.component_id.as_str()
        || release.version != release.descriptor.version.as_str()
    {
        return Err(ControlPlaneError::Invalid(
            "release identity does not match its component descriptor".to_owned(),
        ));
    }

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
