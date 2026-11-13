use std::collections::{BTreeMap, BTreeSet};

use core::{
    audit::{AuditFailurePolicy, AuditPlan, AuditSinkPlan},
    components::{
        AbiVersion, ComponentDescriptor, ComponentId, ComponentType, ComponentVersion, ContractId,
        HostCapability, WIT_CONTRACT_MEDIA_TYPE,
    },
    context::ExecutionContext,
    jobs::{InvocationLimits, Job, TypedObjectRef},
    objects::{ContentDigest, ObjectRef, SignedObjectRef},
    plans::{
        ComponentBinding, InputTransport, OutputTransport, RuntimeLane, ScopePolicy, SecurityPlan,
        TramPlan, TransportPlan, WorkerPlan,
    },
    transport::WorkEnvelope,
};

fn limits() -> InvocationLimits {
    InvocationLimits {
        maximum_memory_bytes: 64 * 1024 * 1024,
        maximum_fuel: 10_000_000,
        timeout_ms: 5_000,
        maximum_output_bytes: 8 * 1024 * 1024,
    }
}

fn binding(id: &str) -> anyhow::Result<ComponentBinding> {
    Ok(ComponentBinding {
        id: id.into(),
        component_type: ComponentType::Worker,
        component_id: ComponentId::declared("valle.csv-to-json")?,
        version: Some(ComponentVersion::declared("0.1.0")?),
        configuration: BTreeMap::new(),
        accepts: BTreeSet::from([ContractId::declared("document.csv")?]),
        emits: BTreeSet::from([ContractId::declared("records.csv.json")?]),
        capabilities: BTreeSet::new(),
        limits: limits(),
    })
}

fn csv_demo_plan() -> anyhow::Result<TramPlan> {
    Ok(TramPlan {
        schema_version: 2,
        system_id: "csv-transform".into(),
        tram_id: "extract".into(),
        bindings: vec![binding("csv-to-json")?],
        systems: vec![],
        routes: vec![],
        page_index: vec![],
        transport: TransportPlan {
            input: InputTransport::Local,
            output: OutputTransport::Stdout,
        },
        security: SecurityPlan {
            scope: ScopePolicy::PublicOnly,
        },
        audit: AuditPlan {
            sink: AuditSinkPlan::Snoop {
                subject: "valle.audit.csv-transform".into(),
            },
            failure_policy: AuditFailurePolicy::Required,
        },
        worker: WorkerPlan {
            artifact_cache_bytes: 256 * 1024 * 1024,
            compiled_cache_bytes: 256 * 1024 * 1024,
            maximum_concurrency: 1,
        },
    })
}

fn descriptor() -> anyhow::Result<ComponentDescriptor> {
    let wit_contract = ObjectRef::immutable(
        "primary",
        "virgil-components",
        "contracts/blake3/ab/abcdef1234567890.wit",
        ContentDigest::blake3("a".repeat(64))?,
        2048,
        WIT_CONTRACT_MEDIA_TYPE,
    )?;
    Ok(ComponentDescriptor {
        component_id: ComponentId::declared("valle.csv-to-json")?,
        version: ComponentVersion::declared("0.1.0")?,
        abi: AbiVersion::declared("valle:vact-demo@0.1.0")?,
        artifact: ObjectRef::immutable(
            "local",
            "dev",
            "csv-to-json.wasm",
            ContentDigest::blake3("a".repeat(64))?,
            32,
            "application/wasm+component",
        )?,
        accepts: BTreeSet::from([ContractId::declared("document.csv")?]),
        emits: BTreeSet::from([ContractId::declared("records.csv.json")?]),
        required_capabilities: BTreeSet::new(),
        default_limits: None,
        wit_contract,
        catalog: core::components::ComponentCatalog::minimal(
            "catalog/csv-to-json",
            "CSV to JSON",
            "Converts CSV documents into JSON records.",
            core::components::ComponentCatalogKind::Extractor,
            core::components::ComponentExecutionMode::Job,
            "extractor",
            "documents",
            &BTreeSet::from([ContractId::declared("document.csv")?]),
            &BTreeSet::from([ContractId::declared("records.csv.json")?]),
        ),
    })
}

fn job() -> anyhow::Result<Job> {
    Ok(Job {
        schema_version: 2,
        id: "job-1".into(),
        idempotency_key: "csv-test-1".into(),
        execution: ExecutionContext::public("execution-1", "trace-1"),
        binding_id: "csv-to-json".into(),
        native_service: None,
        descriptor_ref: Some(SignedObjectRef {
            payload_kind: "component_descriptor".into(),
            schema_version: 1,
            object: ObjectRef::immutable(
                "local",
                "dev",
                "descriptors/csv-to-json-0.1.0.json",
                ContentDigest::blake3("b".repeat(64))?,
                16,
                "application/json",
            )?,
            signing_key_id: "development".into(),
            signature: vec![1],
        }),
        inputs: vec![TypedObjectRef {
            contract: ContractId::declared("document.csv")?,
            object: ObjectRef::immutable(
                "local",
                "dev",
                "companies.csv",
                ContentDigest::blake3("c".repeat(64))?,
                10,
                "text/csv",
            )?,
        }],
        attempt: 0,
        workflow: None,
    })
}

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
    csv_demo_plan()?.validate()
}

#[test]
fn binding_configuration_is_bounded_and_rejects_unsafe_values() -> anyhow::Result<()> {
    let mut plan = csv_demo_plan()?;
    plan.bindings[0]
        .configuration
        .insert("delimiter".into(), "|".into());
    plan.validate()?;

    plan.bindings[0]
        .configuration
        .insert("unsafe".into(), "before\0after".into());
    let error = plan
        .validate()
        .expect_err("configuration containing NUL must fail closed");
    assert!(error.to_string().contains("NUL byte"));

    plan.bindings[0]
        .configuration
        .insert("unsafe".into(), "x".repeat(64 * 1024 + 1));
    let error = plan
        .validate()
        .expect_err("oversized configuration must fail closed");
    assert!(error.to_string().contains("too large"));
    Ok(())
}

#[test]
fn plans_without_configuration_deserialize_as_an_empty_map() -> anyhow::Result<()> {
    let mut document = serde_json::to_value(csv_demo_plan()?)?;
    document["bindings"][0]
        .as_object_mut()
        .expect("binding is an object")
        .remove("configuration");

    let plan: TramPlan = serde_json::from_value(document)?;
    assert!(plan.bindings[0].configuration.is_empty());
    plan.validate()
}

#[test]
fn duplicate_binding_ids_are_rejected() -> anyhow::Result<()> {
    let mut plan = csv_demo_plan()?;
    let mut second = binding("csv-to-json")?;
    second.accepts = BTreeSet::from([ContractId::declared("document.csv")?]);
    plan.bindings.push(second);
    let error = plan.validate().expect_err("duplicate binding id must fail");
    assert!(error.to_string().contains("duplicate component binding id"));
    Ok(())
}

#[test]
fn binding_kind_selects_the_runtime_lane() -> anyhow::Result<()> {
    let system = csv_demo_plan()?;
    assert_eq!(system.runtime_lane()?, RuntimeLane::System);

    let mut service = csv_demo_plan()?;
    service.bindings[0].component_type = ComponentType::Service;
    service.bindings[0].emits.clear();
    assert_eq!(service.runtime_lane()?, RuntimeLane::Service);
    service.validate()?;

    let mut service_descriptor = descriptor()?;
    service_descriptor.emits.clear();
    service_descriptor.catalog.outputs.clear();
    service_descriptor.catalog.kind = core::components::ComponentCatalogKind::Service;
    service_descriptor.catalog.execution_mode = core::components::ComponentExecutionMode::Resident;
    service_descriptor.validate()?;
    service.bindings[0].authorize_descriptor(&service_descriptor)?;
    Ok(())
}

#[test]
fn a_runner_cannot_mix_system_and_service_bindings() -> anyhow::Result<()> {
    let mut plan = csv_demo_plan()?;
    let mut service = binding("fact-store")?;
    service.component_type = ComponentType::Service;
    plan.bindings.push(service);
    let error = plan
        .validate()
        .expect_err("mixed lifecycle lanes must fail");
    assert!(error.to_string().contains("mixes service and system"));
    Ok(())
}

#[test]
fn a_job_references_exactly_one_binding() -> anyhow::Result<()> {
    let job = job()?;
    // `Job.binding_id` is a single field, not a list: structurally a job
    // cannot reference more than one binding.
    assert_eq!(job.binding_id, "csv-to-json");
    job.validate()
}

#[test]
fn component_defaults_cannot_increase_tram_invocation_limits() -> anyhow::Result<()> {
    let plan = csv_demo_plan()?;
    let binding = plan.binding("csv-to-json")?;

    let mut generous = descriptor()?;
    generous.default_limits = Some(InvocationLimits {
        maximum_memory_bytes: u64::MAX,
        maximum_fuel: u64::MAX,
        timeout_ms: u64::MAX,
        maximum_output_bytes: u64::MAX,
    });
    let effective = binding.authorize_descriptor(&generous)?;
    assert_eq!(effective, binding.limits);

    let mut tighter = descriptor()?;
    tighter.default_limits = Some(InvocationLimits {
        maximum_memory_bytes: 1,
        maximum_fuel: 1,
        timeout_ms: 1,
        maximum_output_bytes: 1,
    });
    let effective = binding.authorize_descriptor(&tighter)?;
    assert_eq!(effective.maximum_memory_bytes, 1);
    assert_eq!(effective.maximum_fuel, 1);
    assert_eq!(effective.timeout_ms, 1);
    assert_eq!(effective.maximum_output_bytes, 1);
    Ok(())
}

#[test]
fn serialization_round_trips_for_shared_documents() -> anyhow::Result<()> {
    let plan = csv_demo_plan()?;
    let plan_bytes = serde_json::to_vec(&plan)?;
    assert_eq!(serde_json::from_slice::<TramPlan>(&plan_bytes)?, plan);

    let descriptor = descriptor()?;
    let descriptor_bytes = serde_json::to_vec(&descriptor)?;
    assert_eq!(
        serde_json::from_slice::<ComponentDescriptor>(&descriptor_bytes)?,
        descriptor
    );

    let job = job()?;
    let job_bytes = serde_json::to_vec(&job)?;
    assert_eq!(serde_json::from_slice::<Job>(&job_bytes)?, job);
    Ok(())
}

#[test]
fn runner_plans_use_plain_system_naming_and_accept_the_legacy_field() -> anyhow::Result<()> {
    let plan = csv_demo_plan()?;
    let mut document = serde_json::to_value(&plan)?;
    let object = document
        .as_object_mut()
        .ok_or_else(|| anyhow::anyhow!("runner plan did not serialize as an object"))?;

    let systems = object
        .remove("systems")
        .ok_or_else(|| anyhow::anyhow!("runner plan omitted `systems`"))?;
    assert!(!object.contains_key("ecs_systems"));

    object.insert("ecs_systems".into(), systems);
    assert_eq!(serde_json::from_value::<TramPlan>(document)?, plan);
    Ok(())
}

#[test]
fn work_envelope_is_pinned_to_one_system_and_tram() -> anyhow::Result<()> {
    let envelope = WorkEnvelope {
        schema_version: 1,
        system_id: "csv-transform".into(),
        tram_id: "extract".into(),
        job: job()?,
    };
    envelope.validate_for("csv-transform", "extract")?;
    assert!(envelope.validate_for("another-system", "extract").is_err());
    assert!(
        envelope
            .validate_for("csv-transform", "another-tram")
            .is_err()
    );
    let bytes = serde_json::to_vec(&envelope)?;
    assert_eq!(serde_json::from_slice::<WorkEnvelope>(&bytes)?, envelope);
    Ok(())
}

#[test]
fn required_capability_grant_check_still_works_through_authorize_descriptor() -> anyhow::Result<()>
{
    let plan = csv_demo_plan()?;
    let binding = plan.binding("csv-to-json")?;

    let mut needs_capability = descriptor()?;
    needs_capability.required_capabilities = BTreeSet::from([HostCapability::HttpApprovedSource]);
    let error = binding
        .authorize_descriptor(&needs_capability)
        .expect_err("ungranted capability must be rejected");
    assert!(error.to_string().contains("capability"));
    Ok(())
}
