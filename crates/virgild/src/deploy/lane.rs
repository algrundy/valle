use std::collections::BTreeSet;

use virgil_core::{
    audit::{AuditFailurePolicy, AuditPlan, AuditSinkPlan},
    components::{ComponentId, ComponentVersion, ContractId, HostCapability},
    plans::{
        ComponentSelector, DeploymentPlan, InputTransport, OutputTransport, PipelinePlan,
        ScopePolicy, SecurityPlan, StageLimits, StagePlan, SubsystemPlan, TransportPlan,
        WorkerPlan,
    },
};
use virlang::ManifestDeclaration;

use crate::deploy::{
    deploy_config::DeployedWorker,
    manifest::{ManifestIndex, list, required_number, required_text},
};

const MIB: u64 = 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LaneSubjects {
    pub input: String,
    pub output: String,
}

impl LaneSubjects {
    pub fn for_lane(subsystem_id: &str, lane_id: &str) -> Self {
        let prefix = format!("virgil.systems.{subsystem_id}.{lane_id}");
        Self {
            input: format!("{prefix}.jobs"),
            output: format!("{prefix}.results"),
        }
    }
}

/// Canonical plan bytes plus the worker metadata needed by a deploy agent.
pub struct CompiledLane {
    pub plan: DeploymentPlan,
    pub bytes: Vec<u8>,
    pub worker: DeployedWorker,
}

impl CompiledLane {
    pub fn compile(
        index: &ManifestIndex<'_>,
        lane: &ManifestDeclaration,
        plan_bucket: &str,
    ) -> anyhow::Result<Self> {
        let subjects = LaneSubjects::for_lane(index.subsystem_id(), &lane.id);
        let plan = build_plan(index, lane, &subjects)?;
        let bytes = serde_json::to_vec(&plan)?;
        let plan_digest = blake3::hash(&bytes).to_hex().to_string();
        let plan_key = format!(
            "deployments/{}/{}/{}.json",
            index.subsystem_id(),
            lane.id,
            plan_digest
        );
        let minimum_replicas = required_number(lane, "minimum_replicas")?;
        let maximum_replicas = required_number(lane, "maximum_replicas")?;

        Ok(Self {
            plan,
            bytes,
            worker: DeployedWorker {
                worker_id: lane.id.clone(),
                worker_kind: "lane".into(),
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
    lane: &ManifestDeclaration,
    subjects: &LaneSubjects,
) -> anyhow::Result<DeploymentPlan> {
    let plan = DeploymentPlan {
        schema_version: 1,
        subsystem: SubsystemPlan {
            id: format!("{}-{}", index.subsystem_id(), lane.id),
            pipeline: PipelinePlan {
                stages: stages(index, lane)?,
            },
            security: SecurityPlan {
                scope: scope(index.scope()?)?,
            },
            transport: TransportPlan {
                input: InputTransport::Nats {
                    subject: subjects.input.clone(),
                    consumer: format!("vworker-{}-{}", index.subsystem_id(), lane.id),
                },
                output: OutputTransport::Nats {
                    subject: subjects.output.clone(),
                },
            },
            audit: audit(lane)?,
        },
        worker: WorkerPlan {
            artifact_cache_bytes: 256 * MIB,
            compiled_cache_bytes: 256 * MIB,
            maximum_concurrency: required_number(lane, "concurrency")?,
        },
    };
    plan.validate()?;
    Ok(plan)
}

fn stages(index: &ManifestIndex<'_>, lane: &ManifestDeclaration) -> anyhow::Result<Vec<StagePlan>> {
    list(lane, "components")
        .iter()
        .enumerate()
        .map(|(position, binding)| stage(index, binding, position))
        .collect()
}

fn stage(index: &ManifestIndex<'_>, binding: &str, position: usize) -> anyhow::Result<StagePlan> {
    let (component_id, version) = binding
        .rsplit_once('@')
        .ok_or_else(|| anyhow::anyhow!("invalid component binding `{binding}`"))?;
    let component = index.component(component_id)?;
    Ok(StagePlan {
        id: format!("{component_id}-{position}"),
        component: ComponentSelector {
            id: ComponentId::declared(component_id)?,
            version: Some(ComponentVersion::declared(version)?),
        },
        accepts: contracts(component, "accepts")?,
        emits: contracts(component, "emits")?,
        capabilities: BTreeSet::from([
            HostCapability::ReadInputObject,
            HostCapability::WriteOutputObject,
        ]),
        limits: StageLimits {
            maximum_memory_bytes: 64 * MIB,
            maximum_fuel: 10_000_000,
            timeout_ms: 30_000,
            maximum_output_bytes: 16 * MIB,
        },
    })
}

fn contracts(
    declaration: &ManifestDeclaration,
    field: &str,
) -> anyhow::Result<BTreeSet<ContractId>> {
    list(declaration, field)
        .iter()
        .map(ContractId::declared)
        .collect::<Result<_, _>>()
}

fn audit(lane: &ManifestDeclaration) -> anyhow::Result<AuditPlan> {
    let failure_policy = match required_text(lane, "audit_failure")? {
        "required" => AuditFailurePolicy::Required,
        "best_effort" => AuditFailurePolicy::BestEffort,
        value => anyhow::bail!("invalid audit failure policy `{value}`"),
    };
    Ok(AuditPlan {
        sink: AuditSinkPlan::Snoop {
            subject: required_text(lane, "audit_subject")?.into(),
        },
        failure_policy,
    })
}

fn scope(value: &str) -> anyhow::Result<ScopePolicy> {
    Ok(match value {
        "public" => ScopePolicy::PublicOnly,
        "tenant" => ScopePolicy::TenantOnly,
        "public_or_tenant" => ScopePolicy::PublicOrTenant,
        value => anyhow::bail!("invalid subsystem scope `{value}`"),
    })
}
