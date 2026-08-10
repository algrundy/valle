use core::{
    audit::{AuditFailurePolicy, AuditPlan, AuditSinkPlan},
    components::{ComponentId, ComponentVersion, ContractId},
    objects::{ContentDigest, ObjectRef},
    plans::{
        ComponentSelector, DeploymentPlan, InputTransport, OutputTransport, ScopePolicy,
        SecurityPlan, StageLimits, TransportPlan, WorkerPlan,
    },
};
use std::collections::BTreeSet;

#[test]
fn object_reference_rejects_path_traversal() -> anyhow::Result<()> {
    let result = ObjectRef::immutable(
        "local",
        "dev",
        "../companies.csv",
        ContentDigest::blake3("a".repeat(64))?,
        10,
        "text/csv",
    );
    assert!(result.is_err());
    Ok(())
}

#[test]
fn csv_demo_plan_is_typed_and_validated() -> anyhow::Result<()> {
    let limits = StageLimits {
        maximum_memory_bytes: 64 * 1024 * 1024,
        maximum_fuel: 10_000_000,
        timeout_ms: 5_000,
        maximum_output_bytes: 8 * 1024 * 1024,
    };
    let plan: DeploymentPlan = core::deployment_plan! {
        schema_version: 1,
        subsystem: {
            id: "csv-transform",
            audit: AuditPlan {
                sink: AuditSinkPlan::Snoop { subject: "virgil.audit.csv-transform".into() },
                failure_policy: AuditFailurePolicy::Required,
            },
            security: SecurityPlan {
                scope: ScopePolicy::PublicOnly,
            },
            transport: TransportPlan {
                input: InputTransport::Local,
                output: OutputTransport::Stdout,
            },
            stages: [
                {
                    id: "csv-to-json",
                    component: ComponentSelector {
                        id: ComponentId::declared("virgil.csv-to-json")?,
                        version: Some(ComponentVersion::declared("0.1.0")?),
                    },
                    accepts: BTreeSet::from([ContractId::declared("document.csv")?]),
                    emits: BTreeSet::from([ContractId::declared("records.csv.json")?]),
                    capabilities: BTreeSet::new(),
                    limits: limits,
                }
            ],
        },
        worker: WorkerPlan {
            artifact_cache_bytes: 256 * 1024 * 1024,
            compiled_cache_bytes: 256 * 1024 * 1024,
            maximum_concurrency: 1,
        },
    };
    plan.validate()
}
