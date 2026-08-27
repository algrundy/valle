use std::collections::BTreeSet;

use uuid::Uuid;
use valle_core::{
    audit::{AuditFailurePolicy, AuditPlan, AuditSinkPlan},
    components::{ComponentId, ComponentVersion, ContractId, HostCapability},
    jobs::InvocationLimits,
    objects::{ContentDigest, ObjectRef},
    plans::{
        ComponentBinding, InputTransport, OutputTransport, ScopePolicy, SecurityPlan, TramPlan,
        TransportPlan, WorkerPlan,
    },
};
use valang::{ComponentManifest, ComponentType, Scope, VirlangManifest};

use crate::deploy::deploy_config::{ContainerSpec, DeployedTram, DeploymentConfig, DeploymentPlan};

const MIB: u64 = 1024 * 1024;

/// Lowers every authored system into its own independently deployable plan.
pub fn compile(
    manifest_digest: &str,
    manifest: &VirlangManifest,
    config: &DeploymentConfig,
) -> anyhow::Result<Vec<DeploymentPlan>> {
    anyhow::ensure!(
        !manifest.systems.is_empty(),
        "a deployment requires at least one system"
    );
    let mut deployments = Vec::with_capacity(manifest.systems.len());

    for system in &manifest.systems {
        let mut trams = Vec::<(TramPlan, u32, u32)>::new();

        for declared in &system.components {
            let component = manifest
                .components
                .iter()
                .find(|component| component.id == declared.component)
                .ok_or_else(|| anyhow::anyhow!("missing component `{}`", declared.component))?;
            anyhow::ensure!(
                component.version == declared.version,
                "component `{}` version does not match its system binding",
                component.id
            );

            match component.component_type {
                ComponentType::Worker | ComponentType::Fact => {
                    let tram_id = configured_text(component, "tram").unwrap_or(&component.id);
                    let candidate = tram(&system.id, system.scope, tram_id, component)?;
                    let minimum_replicas = configured_number(component, "minimum_replicas", 1)?;
                    let maximum_replicas =
                        configured_number(component, "maximum_replicas", minimum_replicas)?;
                    anyhow::ensure!(
                        maximum_replicas >= minimum_replicas,
                        "{} maximum replicas is below its minimum",
                        component.id
                    );
                    if let Some((existing, existing_minimum, existing_maximum)) = trams
                        .iter_mut()
                        .find(|(tram, _, _)| tram.tram_id == tram_id)
                    {
                        anyhow::ensure!(
                            existing.transport == candidate.transport
                                && existing.security == candidate.security
                                && existing.audit == candidate.audit
                                && existing.worker == candidate.worker
                                && *existing_minimum == minimum_replicas
                                && *existing_maximum == maximum_replicas,
                            "components grouped into tram `{tram_id}` have incompatible runtime policy"
                        );
                        existing.bindings.extend(candidate.bindings);
                    } else {
                        trams.push((candidate, minimum_replicas, maximum_replicas));
                    }
                }
                ComponentType::Authority | ComponentType::Projection => {}
            }
        }
        anyhow::ensure!(
            !trams.is_empty(),
            "system `{}` contains no executable trams",
            system.id
        );

        let trams = trams
            .into_iter()
            .map(|(plan, minimum, maximum)| {
                deployed_tram(plan, &config.plan_bucket, minimum, maximum)
            })
            .collect::<Result<_, _>>()?;
        deployments.push(DeploymentPlan {
            schema_version: 2,
            deployment_id: Uuid::now_v7(),
            system_id: system.id.clone(),
            manifest_digest: manifest_digest.into(),
            container: ContainerSpec::vworker(&config.worker_image),
            trams,
        });
    }
    Ok(deployments)
}

fn deployed_tram(
    plan: TramPlan,
    bucket: &str,
    minimum_replicas: u32,
    maximum_replicas: u32,
) -> anyhow::Result<DeployedTram> {
    plan.validate()?;
    let bytes = serde_json::to_vec(&plan)?;
    let digest = ContentDigest::blake3(blake3::hash(&bytes).to_hex().to_string())?;
    let key = format!(
        "deployments/{}/trams/{}/{}.json",
        plan.system_id,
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
        minimum_replicas,
        maximum_replicas,
        desired_replicas: minimum_replicas,
        plan,
        object,
    })
}

fn tram(
    system_id: &str,
    scope: Scope,
    tram_id: &str,
    component: &ComponentManifest,
) -> anyhow::Result<TramPlan> {
    let plan = TramPlan {
        schema_version: 2,
        system_id: system_id.into(),
        tram_id: tram_id.into(),
        bindings: vec![binding(component)?],
        transport: TransportPlan {
            input: InputTransport::Nats {
                subject: format!("valle.systems.{system_id}.{tram_id}.jobs"),
                consumer: format!("vworker-{system_id}-{tram_id}"),
            },
            output: OutputTransport::Nats {
                subject: format!("valle.systems.{system_id}.{tram_id}.results"),
            },
        },
        security: SecurityPlan {
            scope: match scope {
                Scope::Public => ScopePolicy::PublicOnly,
                Scope::Tenant => ScopePolicy::TenantOnly,
                Scope::PublicOrTenant => ScopePolicy::PublicOrTenant,
            },
        },
        audit: audit(system_id, tram_id, component)?,
        worker: WorkerPlan {
            artifact_cache_bytes: 256 * MIB,
            compiled_cache_bytes: 256 * MIB,
            maximum_concurrency: configured_number(component, "concurrency", 1)?,
        },
    };
    plan.validate()?;
    Ok(plan)
}

fn binding(component: &ComponentManifest) -> anyhow::Result<ComponentBinding> {
    let mut capabilities = BTreeSet::from([
        HostCapability::ReadInputObject,
        HostCapability::WriteOutputObject,
    ]);
    grant_read_client(
        component,
        "clickhouse",
        HostCapability::ReadClickhouse,
        &mut capabilities,
    )?;
    grant_read_client(
        component,
        "postgres",
        HostCapability::ReadPostgres,
        &mut capabilities,
    )?;

    Ok(ComponentBinding {
        id: component.id.clone(),
        component_type: component.component_type,
        component_id: ComponentId::declared(&component.id)?,
        version: Some(ComponentVersion::declared(&component.version)?),
        accepts: contracts(&component.accepts)?,
        emits: contracts(&component.emits)?,
        capabilities,
        limits: InvocationLimits {
            maximum_memory_bytes: 64 * MIB,
            maximum_fuel: 10_000_000,
            timeout_ms: 30_000,
            maximum_output_bytes: 16 * MIB,
        },
    })
}

fn grant_read_client(
    component: &ComponentManifest,
    field: &str,
    capability: HostCapability,
    capabilities: &mut BTreeSet<HostCapability>,
) -> anyhow::Result<()> {
    let Some(access) = configured_text(component, field) else {
        return Ok(());
    };
    match access {
        "read" | "readonly" => {
            capabilities.insert(capability);
            Ok(())
        }
        "none" => Ok(()),
        value => anyhow::bail!(
            "{} has unsupported `{field}` access `{value}`; only `readonly` is allowed",
            component.id
        ),
    }
}

fn contracts(values: &[String]) -> anyhow::Result<BTreeSet<ContractId>> {
    values
        .iter()
        .map(ContractId::declared)
        .collect::<Result<_, _>>()
}

fn audit(system: &str, tram: &str, component: &ComponentManifest) -> anyhow::Result<AuditPlan> {
    let failure_policy = match configured_text(component, "audit_failure").unwrap_or("required") {
        "required" => AuditFailurePolicy::Required,
        "best_effort" => AuditFailurePolicy::BestEffort,
        value => anyhow::bail!("invalid audit failure policy `{value}`"),
    };
    let subject = configured_text(component, "audit_subject")
        .map(str::to_owned)
        .unwrap_or_else(|| format!("valle.audit.{system}.{tram}"));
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
