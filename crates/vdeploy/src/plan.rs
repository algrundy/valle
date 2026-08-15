use std::collections::BTreeSet;

use virgil_core::{
    audit::{AuditFailurePolicy, AuditPlan, AuditSinkPlan},
    components::{ComponentId, ComponentVersion, ContractId},
    jobs::InvocationLimits,
    plans::{
        ComponentBinding, InputTransport, SubscriptionPlan, OutputTransport, ScopePolicy, SecurityPlan,
        TransportPlan, WorkerPlan,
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

impl VactDevPlan {
    pub fn build(self) -> anyhow::Result<SubscriptionPlan> {
        let component_id = self.component_id.clone();
        let binding = ComponentBinding {
            id: format!("{}-0", self.component_id),
            component_id: ComponentId::declared(self.component_id)?,
            version: Some(ComponentVersion::declared(self.component_version)?),
            accepts: BTreeSet::from([ContractId::declared(self.input_contract)?]),
            emits: BTreeSet::from([ContractId::declared(self.output_contract)?]),
            capabilities: BTreeSet::new(),
            limits: InvocationLimits {
                maximum_memory_bytes: 64 * 1024 * 1024,
                maximum_fuel: 10_000_000,
                timeout_ms: 5_000,
                maximum_output_bytes: 8 * 1024 * 1024,
            },
        };

        let plan = SubscriptionPlan {
            schema_version: 2,
            subsystem_id: self.subsystem_id,
            // `LanePlan` is the current vworker wire type. In Virlang v2 each
            // such isolation boundary contains exactly one component.
            subscription_id: component_id,
            bindings: vec![binding],
            transport: TransportPlan {
                input: InputTransport::Nats {
                    subject: self.input_subject,
                    consumer: "vworker-csv-demo".into(),
                },
                output: OutputTransport::Nats {
                    subject: self.output_subject,
                },
            },
            security: SecurityPlan {
                scope: ScopePolicy::PublicOrTenant,
            },
            audit: AuditPlan {
                sink: AuditSinkPlan::Snoop {
                    subject: self.audit_subject,
                },
                failure_policy: AuditFailurePolicy::Required,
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
