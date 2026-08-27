use std::collections::BTreeSet;

use uuid::Uuid;
use valang::{Scope, SystemManifest, ValangManifest, WorldManifest};
use valle_core::{
    audit::{AuditFailurePolicy, AuditPlan, AuditSinkPlan},
    components::{ComponentId, ComponentType, ComponentVersion, ContractId, HostCapability},
    ecs::{ComponentQuery, ComponentTypeId, SystemAccess},
    jobs::InvocationLimits,
    objects::{ContentDigest, ObjectRef},
    plans::{
        ComponentBinding, EcsSystemPlan, InputTransport, OutputTransport, ScopePolicy,
        SecurityPlan, TramPlan, TransportPlan, WorkerPlan,
    },
};

use crate::proto::deploy::{
    ContainerSpec, DeployedRunner, DeploymentConfig, DeploymentPlan,
};

const MIB: u64 = 1024 * 1024;

pub fn deployed_runner(
    plan: TramPlan,
    bucket: &str,
    minimum_replicas: u32,
    maximum_replicas: u32,
) -> anyhow::Result<DeployedRunner> {
    plan.validate()?;
    let bytes = serde_json::to_vec(&plan)?;
    let digest = ContentDigest::blake3(blake3::hash(&bytes).to_hex().to_string())?;
    let key = format!(
        "deployments/{}/runners/{}/{}.json",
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
    Ok(DeployedRunner {
        minimum_replicas,
        maximum_replicas,
        desired_replicas: minimum_replicas,
        plan,
        object,
    })
}

pub fn runner(world: &WorldManifest, system: &SystemManifest) -> anyhow::Result<TramPlan> {
    let plan = TramPlan {
        schema_version: 3,
        // Compatibility names on the runner wire contract.
        system_id: world.id.clone(),
        tram_id: system.runner.clone(),
        bindings: vec![binding(system)?],
        ecs_systems: vec![ecs_system_plan(system)?],
        transport: TransportPlan {
            input: InputTransport::Nats {
                subject: format!("valle.worlds.{}.{}.runs", world.id, system.runner),
                consumer: format!("vworker-{}-{}", world.id, system.runner),
            },
            output: OutputTransport::Nats {
                subject: format!("valle.worlds.{}.{}.commands", world.id, system.runner),
            },
        },
        security: SecurityPlan {
            scope: match world.scope {
                Scope::Public => ScopePolicy::PublicOnly,
                Scope::Tenant => ScopePolicy::TenantOnly,
                Scope::PublicOrTenant => ScopePolicy::PublicOrTenant,
            },
        },
        audit: audit(&world.id, &system.runner, system)?,
        worker: WorkerPlan {
            artifact_cache_bytes: 256 * MIB,
            compiled_cache_bytes: 256 * MIB,
            maximum_concurrency: configured_number(system, "concurrency", 1)?,
        },
    };
    plan.validate()?;
    Ok(plan)
}

pub fn binding(system: &SystemManifest) -> anyhow::Result<ComponentBinding> {
    let mut capabilities = BTreeSet::from([
        HostCapability::ReadInputObject,
        HostCapability::WriteOutputObject,
    ]);
    grant_read_client(
        system,
        "clickhouse",
        HostCapability::ReadClickhouse,
        &mut capabilities,
    )?;
    grant_read_client(
        system,
        "postgres",
        HostCapability::ReadPostgres,
        &mut capabilities,
    )?;
    Ok(ComponentBinding {
        id: system.id.clone(),
        component_type: ComponentType::Worker,
        component_id: ComponentId::declared(&system.id)?,
        version: Some(ComponentVersion::declared(&system.version)?),
        // Legacy worker contracts mirror ECS read/write access. The exact ECS
        // composition query is preserved separately in `ecs_systems`.
        accepts: contracts(&system.reads)?,
        emits: contracts(&system.writes)?,
        capabilities,
        limits: InvocationLimits {
            maximum_memory_bytes: 64 * MIB,
            maximum_fuel: 10_000_000,
            timeout_ms: 30_000,
            maximum_output_bytes: 16 * MIB,
        },
    })
}

pub fn ecs_system_plan(system: &SystemManifest) -> anyhow::Result<EcsSystemPlan> {
    Ok(EcsSystemPlan {
        binding_id: system.id.clone(),
        query: ComponentQuery {
            all: component_ids(&system.query.all)?,
            any: component_ids(&system.query.any)?,
            none: component_ids(&system.query.none)?,
            changed: component_ids(&system.query.changed)?,
        },
        access: SystemAccess {
            reads: component_ids(&system.reads)?,
            writes: component_ids(&system.writes)?,
        },
    })
}

pub fn component_ids(values: &[String]) -> anyhow::Result<BTreeSet<ComponentTypeId>> {
    values.iter().map(ComponentTypeId::declared).collect()
}

pub fn contracts(values: &[String]) -> anyhow::Result<BTreeSet<ContractId>> {
    values.iter().map(ContractId::declared).collect()
}

pub fn grant_read_client(
    system: &SystemManifest,
    field: &str,
    capability: HostCapability,
    capabilities: &mut BTreeSet<HostCapability>,
) -> anyhow::Result<()> {
    let Some(access) = configured_text(system, field) else {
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
            system.id
        ),
    }
}

pub fn audit(world: &str, runner: &str, system: &SystemManifest) -> anyhow::Result<AuditPlan> {
    let failure_policy = match configured_text(system, "audit_failure").unwrap_or("required") {
        "required" => AuditFailurePolicy::Required,
        "best_effort" => AuditFailurePolicy::BestEffort,
        value => anyhow::bail!("invalid audit failure policy `{value}`"),
    };
    let subject = configured_text(system, "audit_subject")
        .map(str::to_owned)
        .unwrap_or_else(|| format!("valle.audit.{world}.{runner}"));
    Ok(AuditPlan {
        sink: AuditSinkPlan::Snoop { subject },
        failure_policy,
    })
}

pub fn configured_number(system: &SystemManifest, field: &str, default: u32) -> anyhow::Result<u32> {
    let Some(value) = system.configuration.get(field) else {
        return Ok(default);
    };
    let parsed = value.trim().trim_matches('"').parse::<u32>()?;
    anyhow::ensure!(parsed > 0, "{} has a non-positive `{field}`", system.id);
    Ok(parsed)
}

pub fn configured_text<'a>(system: &'a SystemManifest, field: &str) -> Option<&'a str> {
    system
        .configuration
        .get(field)
        .map(|value| value.trim().trim_matches('"'))
}
