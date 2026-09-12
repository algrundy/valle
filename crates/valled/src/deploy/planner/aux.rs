use std::collections::{BTreeMap, BTreeSet};

use uuid::Uuid;
use valang::{BlueprintRef, ConfigValue, RuntimeLane, Scope, SystemManifest, WorldManifest};
use valle_core::{
    audit::{AuditFailurePolicy, AuditPlan, AuditSinkPlan},
    components::{ComponentId, ComponentType, ComponentVersion, ContractId, HostCapability},
    jobs::InvocationLimits,
    objects::{ContentDigest, ObjectRef},
    plans::{
        ComponentBinding, InputTransport, OutputTransport, ScopePolicy, SecurityPlan,
        SystemExecutionPlan, TramPlan, TransportPlan, WorkerPlan,
    },
    world::{ComponentQuery, ComponentTypeId, SystemAccess},
};

use crate::{
    deploy::names::{runner_consumer_name, runner_input_subject, runner_output_subject},
    proto::{deploy::DeployedRunner, security::VworkerServiceConfig},
};

const MIB: u64 = 1024 * 1024;

pub fn deployed_runner(
    plan: TramPlan,
    bucket: &str,
    minimum_replicas: u32,
    maximum_replicas: u32,
) -> anyhow::Result<DeployedRunner> {
    plan.validate()?;
    let service = match plan.runtime_lane()? {
        valle_core::plans::RuntimeLane::System => None,
        valle_core::plans::RuntimeLane::Service => Some(VworkerServiceConfig::empty(
            plan.bindings
                .first()
                .ok_or_else(|| anyhow::anyhow!("service runner has no binding"))?
                .id
                .clone(),
        )),
    };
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
        service,
    })
}

/// Lowers one executable installation into the wire-compatible `TramPlan`
/// consumed by vworker. System-lane installations sharing a `run-on` pool may
/// be grouped by `planner::compile`; a service-lane installation instead owns
/// a resident runner named for that installation.
pub fn runner(
    world: &WorldManifest,
    system: &SystemManifest,
    deployment_id: Uuid,
) -> anyhow::Result<TramPlan> {
    let runner_id = match system.runtime_lane {
        RuntimeLane::System => &system.run_on,
        RuntimeLane::Service => &system.id,
    };

    let plan = TramPlan {
        schema_version: 6,
        // Compatibility names on the runner wire contract.
        system_id: world.id.clone(),
        tram_id: runner_id.clone(),
        bindings: vec![binding(system)?],
        systems: match system.runtime_lane {
            RuntimeLane::System => vec![system_execution_plan(system)?],
            RuntimeLane::Service => vec![],
        },
        transport: TransportPlan {
            input: InputTransport::Nats {
                subject: runner_input_subject(deployment_id, runner_id),
                consumer: runner_consumer_name(deployment_id, runner_id),
            },
            output: OutputTransport::Nats {
                subject: runner_output_subject(deployment_id, runner_id),
            },
        },
        security: SecurityPlan {
            scope: match world.scope {
                Scope::Public => ScopePolicy::PublicOnly,
                Scope::Tenant => ScopePolicy::TenantOnly,
                Scope::PublicOrTenant => ScopePolicy::PublicOrTenant,
            },
        },
        audit: audit(&world.id, runner_id, system)?,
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
        component_type: match system.runtime_lane {
            RuntimeLane::System => ComponentType::Worker,
            RuntimeLane::Service => ComponentType::Service,
        },
        component_id: ComponentId::declared(&system.uses.name)?,
        version: system
            .uses
            .version
            .as_deref()
            .map(ComponentVersion::declared)
            .transpose()?,
        configuration: runtime_configuration(&system.with)?,
        // Legacy worker contracts mirror system read/write access. The exact
        // composition query is preserved separately in `systems`. Contract
        // and component-type ids are always the bare blueprint/fact name —
        // `ComponentTypeId`/`ContractId` tokens can't carry the `@version`
        // suffix a `BlueprintRef` may have, and version pinning is VGate's
        // job, not this system access declaration's.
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

/// Converts Valang's typed `with` map into the Vact component-v1 wire shape.
/// Scalars remain ergonomic strings while lists and objects use compact JSON.
/// The result is pinned into the runner plan, so a work envelope cannot
/// mutate configuration at invocation time.
pub fn runtime_configuration(
    configuration: &BTreeMap<String, ConfigValue>,
) -> anyhow::Result<BTreeMap<String, String>> {
    configuration
        .iter()
        .map(|(key, value)| {
            let value = match value {
                ConfigValue::Text(value) => value.clone(),
                ConfigValue::Int(value) => value.to_string(),
                ConfigValue::Bool(value) => value.to_string(),
                ConfigValue::List(_) | ConfigValue::Object(_) => serde_json::to_string(value)?,
            };
            Ok((key.clone(), value))
        })
        .collect()
}

pub fn system_execution_plan(system: &SystemManifest) -> anyhow::Result<SystemExecutionPlan> {
    Ok(SystemExecutionPlan {
        binding_id: system.id.clone(),
        query: ComponentQuery {
            all: component_ids(&system.r#match.all)?,
            any: component_ids(&system.r#match.any)?,
            none: component_ids(&system.r#match.none)?,
            changed: component_ids(&system.r#match.changed)?,
        },
        access: SystemAccess {
            reads: blueprint_component_ids(&system.reads)?,
            writes: blueprint_component_ids(&system.writes)?,
        },
    })
}

pub fn component_ids(values: &[String]) -> anyhow::Result<BTreeSet<ComponentTypeId>> {
    values.iter().map(ComponentTypeId::declared).collect()
}

/// Same as `component_ids`, for the `reads`/`writes` shape that carries a
/// `BlueprintRef` (possibly versioned) rather than a bare name. Only the
/// name goes into the system access declaration — see the note on `binding`.
pub fn blueprint_component_ids(
    values: &[BlueprintRef],
) -> anyhow::Result<BTreeSet<ComponentTypeId>> {
    values
        .iter()
        .map(|reference| ComponentTypeId::declared(&reference.name))
        .collect()
}

pub fn contracts(values: &[BlueprintRef]) -> anyhow::Result<BTreeSet<ContractId>> {
    values
        .iter()
        .map(|reference| ContractId::declared(&reference.name))
        .collect()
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

/// Reads a numeric deployment knob out of a system's `with` configuration,
/// e.g. `with: { concurrency: 4 }`. Schema v4 types field values at parse
/// time, so a bare integer literal arrives as `ConfigValue::Int` directly;
/// text (bare or quoted) is still accepted and parsed, for configuration
/// authored as a string.
pub fn configured_number(
    system: &SystemManifest,
    field: &str,
    default: u32,
) -> anyhow::Result<u32> {
    let Some(value) = system.with.get(field) else {
        return Ok(default);
    };
    let parsed = match value {
        ConfigValue::Int(number) => u32::try_from(*number).map_err(|_| {
            anyhow::anyhow!("{} has a `{field}` outside the supported range", system.id)
        })?,
        ConfigValue::Text(text) => text.trim().trim_matches('"').parse::<u32>()?,
        _ => anyhow::bail!("{} has a `{field}` that is not a number", system.id),
    };
    anyhow::ensure!(parsed > 0, "{} has a non-positive `{field}`", system.id);
    Ok(parsed)
}

pub fn configured_text<'a>(system: &'a SystemManifest, field: &str) -> Option<&'a str> {
    match system.with.get(field)? {
        ConfigValue::Text(text) => Some(text.trim().trim_matches('"')),
        _ => None,
    }
}
