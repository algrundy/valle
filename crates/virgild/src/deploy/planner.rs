use std::collections::BTreeSet;

use uuid::Uuid;
use virgil_core::{
    audit::{AuditFailurePolicy, AuditPlan, AuditSinkPlan},
    components::{ComponentId, ComponentVersion, ContractId, HostCapability},
    jobs::InvocationLimits,
    objects::{ContentDigest, ObjectRef},
    plans::{
        ComponentBinding, InputTransport, OutputTransport, ScopePolicy, SecurityPlan, TramPlan,
        TransportPlan, WorkerPlan,
    },
};
use virlang::{ComponentManifest, ComponentType, Scope, VirlangManifest};

use crate::deploy::deploy_config::{
    ContainerSpec, DeployedTram, DeploymentConfig, DeploymentPlan, ServicePlan,
};

const MIB: u64 = 1024 * 1024;

/// Lowers one authored subsystem directly into its final deployment document.
/// Object references are content-addressed here; publishing them is the
/// deployer's only remaining responsibility.
pub fn compile(
    manifest_digest: &str,
    manifest: &VirlangManifest,
    config: &DeploymentConfig,
) -> anyhow::Result<DeploymentPlan> {
    anyhow::ensure!(
        manifest.subsystems.len() == 1,
        "a deployment requires exactly one subsystem"
    );
    let subsystem = &manifest.subsystems[0];
    let mut trams = Vec::<TramPlan>::new();
    let mut services = Vec::new();

    for declared in &subsystem.components {
        let component = manifest
            .components
            .iter()
            .find(|component| component.id == declared.component)
            .ok_or_else(|| anyhow::anyhow!("missing component `{}`", declared.component))?;
        anyhow::ensure!(
            component.version == declared.version,
            "component `{}` version does not match its subsystem binding",
            component.id
        );

        match component.component_type {
            ComponentType::Worker | ComponentType::Fact => {
                let tram_id = configured_text(component, "tram").unwrap_or(&component.id);
                let candidate = tram(&subsystem.id, subsystem.scope, tram_id, component)?;
                if let Some(existing) = trams.iter_mut().find(|tram| tram.tram_id == tram_id) {
                    anyhow::ensure!(
                        existing.transport == candidate.transport
                            && existing.security == candidate.security
                            && existing.audit == candidate.audit
                            && existing.worker == candidate.worker,
                        "components grouped into tram `{tram_id}` have incompatible runtime policy"
                    );
                    existing.bindings.extend(candidate.bindings);
                } else {
                    trams.push(candidate);
                }
            }
            ComponentType::Authority | ComponentType::Projection => {
                let minimum_replicas = configured_number(component, "minimum_replicas", 1)?;
                let maximum_replicas =
                    configured_number(component, "maximum_replicas", minimum_replicas)?;
                anyhow::ensure!(
                    maximum_replicas >= minimum_replicas,
                    "{} maximum replicas is below its minimum",
                    component.id
                );
                services.push(ServicePlan {
                    id: component.id.clone(),
                    component_type: component.component_type,
                    minimum_replicas,
                    maximum_replicas,
                });
            }
        }
    }
    anyhow::ensure!(!trams.is_empty(), "subsystem contains no executable trams");

    let trams = trams
        .into_iter()
        .map(|plan| deployed_tram(plan, &config.plan_bucket))
        .collect::<Result<_, _>>()?;

    Ok(DeploymentPlan {
        schema_version: 1,
        deployment_id: Uuid::now_v7(),
        subsystem_id: subsystem.id.clone(),
        manifest_digest: manifest_digest.into(),
        container: ContainerSpec::vworker(&config.worker_image),
        trams,
        services,
    })
}

fn deployed_tram(plan: TramPlan, bucket: &str) -> anyhow::Result<DeployedTram> {
    plan.validate()?;
    let bytes = serde_json::to_vec(&plan)?;
    let digest = ContentDigest::blake3(blake3::hash(&bytes).to_hex().to_string())?;
    let key = format!(
        "deployments/{}/trams/{}/{}.json",
        plan.subsystem_id,
        plan.tram_id,
        digest.hex()
    );
    let object = ObjectRef::immutable(
        "primary",
        bucket,
        key,
        digest,
        bytes.len() as u64,
        "application/json",
    )?;
    Ok(DeployedTram {
        desired_replicas: plan.worker.minimum_replicas,
        plan,
        object,
    })
}

fn tram(
    subsystem_id: &str,
    scope: Scope,
    tram_id: &str,
    component: &ComponentManifest,
) -> anyhow::Result<TramPlan> {
    let minimum_replicas = configured_number(component, "minimum_replicas", 1)?;
    let maximum_replicas = configured_number(component, "maximum_replicas", minimum_replicas)?;
    let plan = TramPlan {
        schema_version: 1,
        subsystem_id: subsystem_id.into(),
        tram_id: tram_id.into(),
        bindings: vec![binding(component)?],
        transport: TransportPlan {
            input: InputTransport::Nats {
                subject: format!("virgil.systems.{subsystem_id}.{tram_id}.jobs"),
                consumer: format!("vworker-{subsystem_id}-{tram_id}"),
            },
            output: OutputTransport::Nats {
                subject: format!("virgil.systems.{subsystem_id}.{tram_id}.results"),
            },
        },
        security: SecurityPlan {
            scope: match scope {
                Scope::Public => ScopePolicy::PublicOnly,
                Scope::Tenant => ScopePolicy::TenantOnly,
                Scope::PublicOrTenant => ScopePolicy::PublicOrTenant,
            },
        },
        audit: audit(subsystem_id, tram_id, component)?,
        worker: WorkerPlan {
            minimum_replicas,
            maximum_replicas,
            artifact_cache_bytes: 256 * MIB,
            compiled_cache_bytes: 256 * MIB,
            maximum_concurrency: configured_number(component, "concurrency", 1)?,
        },
    };
    plan.validate()?;
    Ok(plan)
}

fn binding(component: &ComponentManifest) -> anyhow::Result<ComponentBinding> {
    Ok(ComponentBinding {
        id: component.id.clone(),
        component_id: ComponentId::declared(&component.id)?,
        version: Some(ComponentVersion::declared(&component.version)?),
        accepts: contracts(&component.accepts)?,
        emits: contracts(&component.emits)?,
        capabilities: BTreeSet::from([
            HostCapability::ReadInputObject,
            HostCapability::WriteOutputObject,
        ]),
        limits: InvocationLimits {
            maximum_memory_bytes: 64 * MIB,
            maximum_fuel: 10_000_000,
            timeout_ms: 30_000,
            maximum_output_bytes: 16 * MIB,
        },
    })
}

fn contracts(values: &[String]) -> anyhow::Result<BTreeSet<ContractId>> {
    values
        .iter()
        .map(ContractId::declared)
        .collect::<Result<_, _>>()
}

fn audit(subsystem: &str, tram: &str, component: &ComponentManifest) -> anyhow::Result<AuditPlan> {
    let failure_policy = match configured_text(component, "audit_failure").unwrap_or("required") {
        "required" => AuditFailurePolicy::Required,
        "best_effort" => AuditFailurePolicy::BestEffort,
        value => anyhow::bail!("invalid audit failure policy `{value}`"),
    };
    let subject = configured_text(component, "audit_subject")
        .map(str::to_owned)
        .unwrap_or_else(|| format!("virgil.audit.{subsystem}.{tram}"));
    Ok(AuditPlan {
        sink: AuditSinkPlan::Snoop { subject },
        failure_policy,
    })
}

fn configured_number(
    component: &ComponentManifest,
    field: &str,
    default: u32,
) -> anyhow::Result<u32> {
    let Some(value) = component.configuration.get(field) else {
        return Ok(default);
    };
    let parsed = value.trim().trim_matches('"').parse::<u32>()?;
    anyhow::ensure!(parsed > 0, "{} has a non-positive `{field}`", component.id);
    Ok(parsed)
}

fn configured_text<'a>(component: &'a ComponentManifest, field: &str) -> Option<&'a str> {
    component
        .configuration
        .get(field)
        .map(|value| value.trim().trim_matches('"'))
}
