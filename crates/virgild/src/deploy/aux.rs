use std::collections::{BTreeMap, BTreeSet};

use virgil_core::{
    audit::{AuditFailurePolicy, AuditPlan, AuditSinkPlan},
    components::{ComponentId, ComponentVersion, ContractId, HostCapability},
    plans::{
        ComponentSelector, DeploymentPlan, InputTransport, OutputTransport, PipelinePlan,
        ScopePolicy, SecurityPlan, StageLimits, StagePlan, SubsystemPlan, TransportPlan,
        WorkerPlan,
    },
};
use virlang::{ManifestDeclaration, SubsystemScope, VirlangManifest};

pub fn subsystem(
    manifest: &VirlangManifest,
) -> anyhow::Result<&virlang::DeclarationManifest<virlang::SubsystemPlan>> {
    manifest
        .declarations
        .iter()
        .find_map(|value| match value {
            ManifestDeclaration::Subsystem(value) => Some(value.as_ref()),
            _ => None,
        })
        .ok_or_else(|| anyhow::anyhow!("manifest contains no subsystem"))
}

pub fn components(
    manifest: &VirlangManifest,
) -> BTreeMap<String, &virlang::DeclarationManifest<virlang::ComponentPlan>> {
    manifest
        .declarations
        .iter()
        .filter_map(|value| match value {
            ManifestDeclaration::Component(value) => Some((value.id.clone(), value.as_ref())),
            _ => None,
        })
        .collect()
}

pub fn lane_plan(
    subsystem_id: &str,
    scope: SubsystemScope,
    lane: &virlang::DeclarationManifest<virlang::LanePlan>,
    components: &BTreeMap<String, &virlang::DeclarationManifest<virlang::ComponentPlan>>,
    input_subject: &str,
    output_subject: &str,
) -> anyhow::Result<DeploymentPlan> {
    let stages = lane
        .plan
        .components
        .iter()
        .enumerate()
        .map(|(index, binding)| {
            let component = components.get(&binding.component.0).ok_or_else(|| {
                anyhow::anyhow!(
                    "component `{}` is not declared in the manifest",
                    binding.component.0
                )
            })?;
            Ok(StagePlan {
                id: format!("{}-{index}", binding.component.0),
                component: ComponentSelector {
                    id: ComponentId::declared(&binding.component.0)?,
                    version: Some(ComponentVersion::declared(&binding.version)?),
                },
                accepts: component
                    .plan
                    .accepts
                    .iter()
                    .map(|value| ContractId::declared(&value.0))
                    .collect::<Result<BTreeSet<_>, _>>()?,
                emits: component
                    .plan
                    .emits
                    .iter()
                    .map(|value| ContractId::declared(&value.0))
                    .collect::<Result<BTreeSet<_>, _>>()?,
                capabilities: BTreeSet::from([
                    HostCapability::ReadInputObject,
                    HostCapability::WriteOutputObject,
                ]),
                limits: StageLimits {
                    maximum_memory_bytes: 64 * 1024 * 1024,
                    maximum_fuel: 10_000_000,
                    timeout_ms: 30_000,
                    maximum_output_bytes: 16 * 1024 * 1024,
                },
            })
        })
        .collect::<anyhow::Result<Vec<_>>>()?;
    let (sink, failure_policy) = match &lane.plan.audit.sink {
        virlang::AuditSinkPlan::Snoop { subject } => (
            AuditSinkPlan::Snoop {
                subject: subject.clone(),
            },
            match lane.plan.audit.failure_policy {
                virlang::AuditFailurePolicy::Required => AuditFailurePolicy::Required,
                virlang::AuditFailurePolicy::BestEffort => AuditFailurePolicy::BestEffort,
            },
        ),
    };
    let plan = DeploymentPlan {
        schema_version: 1,
        subsystem: SubsystemPlan {
            id: format!("{subsystem_id}-{}", lane.id),
            pipeline: PipelinePlan { stages },
            security: SecurityPlan {
                scope: match scope {
                    SubsystemScope::Public => ScopePolicy::PublicOnly,
                    SubsystemScope::Tenant => ScopePolicy::TenantOnly,
                    SubsystemScope::PublicOrTenant => ScopePolicy::PublicOrTenant,
                },
            },
            transport: TransportPlan {
                input: InputTransport::Nats {
                    subject: input_subject.into(),
                    consumer: format!("vworker-{subsystem_id}-{}", lane.id),
                },
                output: OutputTransport::Nats {
                    subject: output_subject.into(),
                },
            },
            audit: AuditPlan {
                sink,
                failure_policy,
            },
        },
        worker: WorkerPlan {
            artifact_cache_bytes: 256 * 1024 * 1024,
            compiled_cache_bytes: 256 * 1024 * 1024,
            maximum_concurrency: lane.plan.concurrency,
        },
    };
    plan.validate()?;
    Ok(plan)
}

pub fn safe_name(value: &str) -> String {
    value
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() || matches!(character, '-' | '_') {
                character
            } else {
                '-'
            }
        })
        .collect()
}

pub fn required(name: &str) -> anyhow::Result<String> {
    let value = std::env::var(name).map_err(|_| anyhow::anyhow!("{name} is required"))?;
    anyhow::ensure!(!value.trim().is_empty(), "{name} cannot be empty");
    Ok(value)
}

pub fn optional(name: &str, default: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| default.into())
}

pub fn boolean(name: &str, default: bool) -> anyhow::Result<bool> {
    match std::env::var(name) {
        Ok(value) => Ok(value.parse()?),
        Err(std::env::VarError::NotPresent) => Ok(default),
        Err(error) => Err(error.into()),
    }
}
