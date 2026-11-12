use chrono::Utc;
use uuid::Uuid;
use valle_core::{
    components::ComponentType,
    context::DataScope,
    jobs::{Job, NativeServiceTarget},
    plans::{InputTransport, TramPlan},
    releases::ComponentRelease,
    services::TransformRef,
    transport::WorkEnvelope,
    workflow::WorkflowState,
};

use crate::proto::{
    domain::{DispatchJob, ScheduleRequest},
    error::ControlPlaneError,
    security::NativeServiceRuntime,
    transform::TransformBindingAuthority,
};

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
    workflow: Option<WorkflowState>,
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
        descriptor_ref: Some(release.descriptor_ref.clone()),
        native_service: None,
        inputs: request.inputs.clone(),
        attempt: 0,
        workflow,
    };

    job.validate()
        .map_err(|error| ControlPlaneError::Invalid(error.to_string()))?;

    Ok(job)
}

/// The service-lane counterpart: the job targets the native service the
/// promoted deployment resolved for this binding, and — for a transform
/// binding — the exact catalog revision Valled pinned. There is no WASM
/// descriptor to reference, so none is invented.
pub fn build_service_job(
    service_plan: &TramPlan,
    request: &ScheduleRequest,
    dispatch_id: Uuid,
    native: &NativeServiceRuntime,
    transform: Option<(&TransformBindingAuthority, TransformRef)>,
    workflow: Option<WorkflowState>,
) -> Result<Job, ControlPlaneError> {
    let invalid = |error: anyhow::Error| ControlPlaneError::Invalid(error.to_string());
    let binding = service_plan.binding(&request.system_id).map_err(invalid)?;
    if binding.component_type != ComponentType::Service {
        return Err(ControlPlaneError::Invalid(format!(
            "binding `{}` is not a service binding",
            binding.id
        )));
    }
    binding
        .authorize_native_service_descriptor(&native.descriptor)
        .map_err(invalid)?;
    for input in &request.inputs {
        if !binding.accepts.contains(&input.contract) {
            return Err(ControlPlaneError::Invalid(format!(
                "binding `{}` does not accept input contract `{}`",
                binding.id,
                input.contract.as_str()
            )));
        }
    }

    let transform = match transform {
        Some((authority, reference)) => {
            if authority.binding_id != binding.id {
                return Err(ControlPlaneError::Invalid(
                    "transform authority belongs to another binding".into(),
                ));
            }
            let valid_inputs = match request.inputs.as_slice() {
                [source] if !authority.requires_provenance => source.contract == authority.input_contract,
                [source, capture] if authority.requires_provenance => {
                    source.contract == authority.input_contract
                        && capture.contract.as_str() == valle_core::services::FACT_PROVENANCE_CONTRACT
                }
                _ => false,
            };
            if !valid_inputs {
                return Err(ControlPlaneError::Invalid(format!(
                    "transform binding `{}` requires one `{}` input{}",
                    binding.id,
                    authority.input_contract.as_str(),
                    if authority.requires_provenance { " followed by a target-capture-v1 input" } else { "" },
                )));
            }
            Some(reference)
        }
        None => None,
    };

    let job = Job {
        schema_version: 2,
        id: dispatch_id.to_string(),
        idempotency_key: request.idempotency_key.clone(),
        execution: request.execution.clone(),
        binding_id: binding.id.clone(),
        descriptor_ref: None,
        native_service: Some(NativeServiceTarget {
            service_id: native.descriptor.service_id.clone(),
            version: native.descriptor.version.clone(),
            image: native.descriptor.image.clone(),
            transform,
        }),
        inputs: request.inputs.clone(),
        attempt: 0,
        workflow,
    };
    job.validate().map_err(invalid)?;
    Ok(job)
}

/// Wraps an authorized job for the runner's own input subject.
pub fn dispatch(
    plan: &TramPlan,
    dispatch_id: Uuid,
    job: Job,
) -> Result<DispatchJob, ControlPlaneError> {
    let subject = match &plan.transport.input {
        InputTransport::Nats { subject, .. } => subject.clone(),
        InputTransport::Local => {
            return Err(ControlPlaneError::Invalid(
                "scheduled tram cannot use local input".into(),
            ));
        }
    };
    Ok(DispatchJob {
        dispatch_id,
        subject,
        envelope: WorkEnvelope {
            schema_version: 1,
            system_id: plan.system_id.clone(),
            tram_id: plan.tram_id.clone(),
            job,
        },
        created_at: Utc::now(),
    })
}

/// The idempotency scope for a request: one per tenant, so two tenants
/// choosing the same key never collide.
pub fn idempotency_scope(scope: &DataScope) -> String {
    match scope {
        DataScope::Public => "public".into(),
        DataScope::Private { tenant } => format!("tenant:{}", tenant.tenant_id().as_str()),
    }
}

/// What a replay of an ordinary scheduled job must repeat exactly: the same
/// target and the same immutable inputs, in the same scope. Execution and
/// trace ids may differ on a retry and are excluded.
pub fn scheduled_request_digest(request: &ScheduleRequest) -> Result<String, ControlPlaneError> {
    let bytes = serde_json::to_vec(&(
        "valled.scheduled-job.v1",
        &request.world_id,
        &request.system_id,
        idempotency_scope(&request.execution.scope),
        &request.inputs,
    ))?;
    Ok(blake3::hash(&bytes).to_hex().to_string())
}

/// What a replay must repeat exactly. Execution and trace ids, and the
/// tenant's authorization revision, are excluded: a client retrying the same
/// work may legitimately carry new ones.
pub fn transform_request_digest(
    request: &ScheduleRequest,
    transform_id: &str,
) -> Result<String, ControlPlaneError> {
    let bytes = serde_json::to_vec(&(
        "valled.transform-job.v1",
        &request.world_id,
        &request.system_id,
        transform_id,
        idempotency_scope(&request.execution.scope),
        &request.inputs,
    ))?;
    Ok(blake3::hash(&bytes).to_hex().to_string())
}
