use core::{
    audit::{AuditFailurePolicy, AuditPlan, AuditSinkPlan},
    components::{AbiVersion, ComponentId, ComponentVersion, ContractId},
    objects::{ContentDigest, ObjectRef},
    plans::{
        ComponentSelector, DeploymentPlan, InputTransport, OutputTransport, ScopePolicy,
        SecurityPlan, StageLimits, TransportPlan, WorkerPlan,
    },
};
use std::collections::BTreeSet;

fn audit(subject: &str) -> AuditPlan {
    AuditPlan {
        sink: AuditSinkPlan::Snoop {
            subject: subject.into(),
        },
        failure_policy: AuditFailurePolicy::Required,
    }
}

fn plan() -> anyhow::Result<DeploymentPlan> {
    Ok(core::deployment_plan! {
        schema_version: 1,
        subsystem: {
            id: "csv-transform",
            security: SecurityPlan { scope: ScopePolicy::PublicOnly },
            transport: TransportPlan {
                input: InputTransport::Local,
                output: OutputTransport::Stdout,
            },
            stages: [{
                id: "csv-to-json",
                component: ComponentSelector {
                    id: ComponentId::declared("virgil.csv-to-json")?,
                    version: Some(ComponentVersion::declared("0.1.0")?),
                },
                accepts: BTreeSet::from([ContractId::declared("document.csv")?]),
                emits: BTreeSet::from([ContractId::declared("records.csv.json")?]),
                capabilities: BTreeSet::new(),
                limits: StageLimits {
                    maximum_memory_bytes: 64 * 1024 * 1024,
                    maximum_fuel: 10_000_000,
                    timeout_ms: 5_000,
                    maximum_output_bytes: 8 * 1024 * 1024,
                },
            }],
            audit: audit("virgil.audit.csv-transform"),
        },
        worker: WorkerPlan {
            artifact_cache_bytes: 256 * 1024 * 1024,
            compiled_cache_bytes: 256 * 1024 * 1024,
            maximum_concurrency: 1,
        },
    })
}

#[test]
fn csv_demo_plan_is_typed_and_validated() -> anyhow::Result<()> {
    plan()?.validate()
}

#[test]
fn audit_subject_is_exact_and_cannot_use_wildcards() {
    assert!(audit("virgil.audit.csv-transform").validate().is_ok());
    assert!(audit("virgil.audit.*").validate().is_err());
    assert!(audit("virgil..audit").validate().is_err());
    assert!(audit("").validate().is_err());
}

#[test]
fn deployment_validation_includes_audit_policy() -> anyhow::Result<()> {
    let mut value = plan()?;
    value.subsystem.audit = audit("virgil.audit.>");
    assert!(value.validate().is_err());
    Ok(())
}

#[test]
fn duplicate_stage_ids_are_rejected() -> anyhow::Result<()> {
    let mut value = plan()?;
    value
        .subsystem
        .pipeline
        .stages
        .push(value.subsystem.pipeline.stages[0].clone());
    assert!(value.validate().is_err());
    Ok(())
}

#[test]
fn zero_worker_and_stage_limits_are_rejected() -> anyhow::Result<()> {
    let mut value = plan()?;
    value.worker.maximum_concurrency = 0;
    assert!(value.validate().is_err());
    let mut value = plan()?;
    value.subsystem.pipeline.stages[0].limits.maximum_fuel = 0;
    assert!(value.validate().is_err());
    Ok(())
}

#[test]
fn object_reference_rejects_path_traversal_urls_and_absolute_keys() -> anyhow::Result<()> {
    let digest = ContentDigest::blake3("a".repeat(64))?;
    for key in [
        "../companies.csv",
        "https://example.test/a",
        "/absolute.csv",
    ] {
        assert!(ObjectRef::immutable("local", "dev", key, digest.clone(), 10, "text/csv").is_err());
    }
    Ok(())
}

#[test]
fn digest_validation_normalizes_case_and_rejects_malformed_values() -> anyhow::Result<()> {
    let digest = ContentDigest::blake3("A".repeat(64))?;
    assert_eq!(digest.hex(), "a".repeat(64));
    assert!(ContentDigest::blake3("a".repeat(63)).is_err());
    assert!(ContentDigest::blake3("z".repeat(64)).is_err());
    Ok(())
}

#[test]
fn abi_versions_accept_vact_package_notation() -> anyhow::Result<()> {
    let abi = AbiVersion::declared("virgil:vact-demo@0.1.0")?;
    assert_eq!(abi.as_str(), "virgil:vact-demo@0.1.0");
    assert!(AbiVersion::declared("virgil vact@1").is_err());
    Ok(())
}
