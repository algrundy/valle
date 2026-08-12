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
use virlang::{DeclarationKind as Kind, ManifestDeclaration, VirlangManifest};

pub fn subsystem(manifest: &VirlangManifest) -> anyhow::Result<&ManifestDeclaration> {
    manifest
        .subsystem()
        .ok_or_else(|| anyhow::anyhow!("manifest contains no subsystem"))
}

pub fn components(manifest: &VirlangManifest) -> BTreeMap<String, &ManifestDeclaration> {
    manifest
        .declarations_of(Kind::Component)
        .map(|component| (component.id.clone(), component))
        .collect()
}

pub fn lane_plan(
    subsystem_id: &str,
    scope: &str,
    lane: &ManifestDeclaration,
    components: &BTreeMap<String, &ManifestDeclaration>,
    input_subject: &str,
    output_subject: &str,
) -> anyhow::Result<DeploymentPlan> {
    let stages = list(lane, "components")?
        .iter()
        .enumerate()
        .map(|(index, binding)| {
            let (component_id, version) = binding
                .rsplit_once('@')
                .ok_or_else(|| anyhow::anyhow!("invalid component binding `{binding}`"))?;
            let component = components.get(component_id).ok_or_else(|| {
                anyhow::anyhow!("component `{component_id}` is not declared in the manifest")
            })?;
            Ok(StagePlan {
                id: format!("{component_id}-{index}"),
                component: ComponentSelector {
                    id: ComponentId::declared(component_id)?,
                    version: Some(ComponentVersion::declared(version)?),
                },
                accepts: list(component, "accepts")?
                    .iter()
                    .map(ContractId::declared)
                    .collect::<Result<BTreeSet<_>, _>>()?,
                emits: list(component, "emits")?
                    .iter()
                    .map(ContractId::declared)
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

    let failure_policy = match text(lane, "audit_failure")? {
        "required" => AuditFailurePolicy::Required,
        "best_effort" => AuditFailurePolicy::BestEffort,
        value => anyhow::bail!("invalid audit failure policy `{value}`"),
    };
    let scope = match scope {
        "public" => ScopePolicy::PublicOnly,
        "tenant" => ScopePolicy::TenantOnly,
        "public_or_tenant" => ScopePolicy::PublicOrTenant,
        value => anyhow::bail!("invalid subsystem scope `{value}`"),
    };
    let plan = DeploymentPlan {
        schema_version: 1,
        subsystem: SubsystemPlan {
            id: format!("{subsystem_id}-{}", lane.id),
            pipeline: PipelinePlan { stages },
            security: SecurityPlan { scope },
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
                sink: AuditSinkPlan::Snoop {
                    subject: text(lane, "audit_subject")?.into(),
                },
                failure_policy,
            },
        },
        worker: WorkerPlan {
            artifact_cache_bytes: 256 * 1024 * 1024,
            compiled_cache_bytes: 256 * 1024 * 1024,
            maximum_concurrency: number(lane, "concurrency")?,
        },
    };
    plan.validate()?;
    Ok(plan)
}

fn text<'a>(declaration: &'a ManifestDeclaration, field: &str) -> anyhow::Result<&'a str> {
    declaration
        .text(field)
        .ok_or_else(|| anyhow::anyhow!("{} has no text field `{field}`", declaration.id))
}

fn list<'a>(declaration: &'a ManifestDeclaration, field: &str) -> anyhow::Result<&'a [String]> {
    Ok(declaration.list(field).unwrap_or_default())
}

fn number(declaration: &ManifestDeclaration, field: &str) -> anyhow::Result<u32> {
    declaration
        .number(field)
        .ok_or_else(|| anyhow::anyhow!("{} has no integer field `{field}`", declaration.id))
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
