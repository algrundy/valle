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

#[derive(Debug, Clone)]
pub struct VactDevPlan {
    pub subsystem_id: String,
    pub component_id: String,
    pub component_version: String,
    pub input_contract: String,
    pub output_contract: String,
    pub input_subject: String,
    pub output_subject: String,
    pub audit_subject: String,
}

impl Default for VactDevPlan {
    fn default() -> Self {
        Self {
            subsystem_id: "csv-demo".into(),
            component_id: "virgil.csv-to-json".into(),
            component_version: "0.1.0".into(),
            input_contract: "document.csv".into(),
            output_contract: "records.csv.json".into(),
            input_subject: "virgil.csv-demo.jobs".into(),
            output_subject: "virgil.csv-demo.results".into(),
            audit_subject: "virgil.audit.csv-demo".into(),
        }
    }
}

impl VactDevPlan {
    pub fn build(self) -> anyhow::Result<DeploymentPlan> {
        let plan = DeploymentPlan {
            schema_version: 1,
            subsystem: SubsystemPlan {
                id: self.subsystem_id,
                pipeline: PipelinePlan {
                    stages: vec![StagePlan {
                        id: "csv-to-json".into(),
                        component: ComponentSelector {
                            id: ComponentId::declared(self.component_id)?,
                            version: Some(ComponentVersion::declared(self.component_version)?),
                        },
                        accepts: BTreeSet::from([ContractId::declared(self.input_contract)?]),
                        emits: BTreeSet::from([ContractId::declared(self.output_contract)?]),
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
                    }],
                },
                security: SecurityPlan {
                    scope: ScopePolicy::PublicOrTenant,
                },
                transport: TransportPlan {
                    input: InputTransport::Nats {
                        subject: self.input_subject,
                        consumer: "vworker-csv-demo".into(),
                    },
                    output: OutputTransport::Nats {
                        subject: self.output_subject,
                    },
                },
                audit: AuditPlan {
                    sink: AuditSinkPlan::Snoop {
                        subject: self.audit_subject,
                    },
                    failure_policy: AuditFailurePolicy::Required,
                },
            },
            worker: WorkerPlan {
                artifact_cache_bytes: 256 * 1024 * 1024,
                compiled_cache_bytes: 256 * 1024 * 1024,
                maximum_concurrency: 1,
            },
        };
        plan.validate()?;
        Ok(plan)
    }
}
