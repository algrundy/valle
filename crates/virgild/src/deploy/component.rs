use std::collections::BTreeSet;

use virgil_core::{
    audit::{AuditFailurePolicy, AuditPlan, AuditSinkPlan},
    components::{ComponentId, ComponentVersion, ContractId, HostCapability},
    jobs::InvocationLimits,
    plans::{
        ComponentBinding as RuntimeBinding, InputTransport, SubscriptionPlan, OutputTransport, ScopePolicy,
        SecurityPlan, TransportPlan, WorkerPlan,
    },
};
use virlang::{ComponentBinding, ComponentManifest, Scope};

use crate::deploy::{
    deploy_config::DeployedWorker,
    manifest::{ManifestIndex, configured_number, configured_text},
};

const MIB: u64 = 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComponentSubjects {
    pub input: String,
    pub output: String,
}
impl ComponentSubjects {
    pub fn for_component(subsystem_id: &str, component_id: &str) -> Self {
        let prefix = format!("virgil.systems.{subsystem_id}.{component_id}");
        Self {
            input: format!("{prefix}.jobs"),
            output: format!("{prefix}.results"),
        }
    }
}

/// One immutable runtime plan for one component bound into a subsystem.
/// `LanePlan` is the vworker wire type; lanes are not part of Virlang.
pub struct CompiledComponent {
    pub plan: SubscriptionPlan,
    pub bytes: Vec<u8>,
    pub worker: DeployedWorker,
}

impl CompiledComponent {
    pub fn compile(
        index: &ManifestIndex<'_>,
        declared: &ComponentBinding,
        component: &ComponentManifest,
        plan_bucket: &str,
    ) -> anyhow::Result<Self> {
        let subjects = ComponentSubjects::for_component(index.subsystem_id(), &component.id);
        let plan = build_plan(index, declared, component, &subjects)?;
        let bytes = serde_json::to_vec(&plan)?;
        let plan_digest = blake3::hash(&bytes).to_hex().to_string();
        let plan_key = format!(
            "deployments/{}/components/{}/{}.json",
            index.subsystem_id(),
            component.id,
            plan_digest
        );
        let minimum_replicas = configured_number(component, "minimum_replicas", 1)?;
        let maximum_replicas = configured_number(component, "maximum_replicas", minimum_replicas)?;
        anyhow::ensure!(
            maximum_replicas >= minimum_replicas,
            "{} maximum replicas is below its minimum",
            component.id
        );
        Ok(Self {
            plan,
            bytes,
            worker: DeployedWorker {
                worker_id: component.id.clone(),
                worker_kind: component
                    .component_type
                    .folder()
                    .trim_end_matches('s')
                    .into(),
                minimum_replicas,
                maximum_replicas,
                desired_replicas: minimum_replicas,
                input_subject: subjects.input,
                output_subject: subjects.output,
                plan_bucket: plan_bucket.into(),
                plan_key,
                plan_digest,
            },
        })
    }
}

pub fn build_plan(
    index: &ManifestIndex<'_>,
    declared: &ComponentBinding,
    component: &ComponentManifest,
    subjects: &ComponentSubjects,
) -> anyhow::Result<SubscriptionPlan> {
    anyhow::ensure!(
        declared.component == component.id && declared.version == component.version,
        "component binding does not match manifest"
    );
    let plan = SubscriptionPlan {
        schema_version: 2,
        subsystem_id: index.subsystem_id().into(),
        subscription_id: component.id.clone(),
        bindings: vec![runtime_binding(component)?],
        transport: TransportPlan {
            input: InputTransport::Nats {
                subject: subjects.input.clone(),
                consumer: format!("vworker-{}-{}", index.subsystem_id(), component.id),
            },
            output: OutputTransport::Nats {
                subject: subjects.output.clone(),
            },
        },
        security: SecurityPlan {
            scope: scope(index.scope()),
        },
        audit: audit(index.subsystem_id(), component)?,
        worker: WorkerPlan {
            artifact_cache_bytes: 256 * MIB,
            compiled_cache_bytes: 256 * MIB,
            maximum_concurrency: configured_number(component, "concurrency", 1)?,
        },
    };
    plan.validate()?;
    Ok(plan)
}

fn runtime_binding(component: &ComponentManifest) -> anyhow::Result<RuntimeBinding> {
    Ok(RuntimeBinding {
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
fn audit(subsystem_id: &str, component: &ComponentManifest) -> anyhow::Result<AuditPlan> {
    let failure_policy = match configured_text(component, "audit_failure").unwrap_or("required") {
        "required" => AuditFailurePolicy::Required,
        "best_effort" => AuditFailurePolicy::BestEffort,
        v => anyhow::bail!("invalid audit failure policy `{v}`"),
    };
    let subject = configured_text(component, "audit_subject")
        .map(str::to_owned)
        .unwrap_or_else(|| format!("virgil.audit.{subsystem_id}.{}", component.id));
    Ok(AuditPlan {
        sink: AuditSinkPlan::Snoop { subject },
        failure_policy,
    })
}
fn scope(value: Scope) -> ScopePolicy {
    match value {
        Scope::Public => ScopePolicy::PublicOnly,
        Scope::Tenant => ScopePolicy::TenantOnly,
        Scope::PublicOrTenant => ScopePolicy::PublicOrTenant,
    }
}
