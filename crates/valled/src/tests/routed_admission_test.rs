//! Database-backed tests for routed transform admission. Requires
//! `VALLED_TEST_DATABASE_URL`.

use std::{collections::BTreeSet, sync::Arc};

use uuid::Uuid;
use valle_core::{
    components::{
        ComponentCatalog, ComponentCatalogKind, ComponentExecutionMode, ComponentId, ContractId,
    },
    context::ExecutionContext,
    jobs::TypedObjectRef,
    objects::{ContentDigest, ObjectRef},
    services::{NativeServiceDescriptor, TransformNamespace, TransformRef},
    workflow::{WorkflowCompletion, WorkflowState},
};

use super::{
    staged_activation_test::{
        TestActuator, compile_and_stage_with_services, connect_url, mark_healthy,
    },
    transform_catalog_test::{
        TRANSFORM_ID, register_and_activate, unique_namespace, vtransform_descriptor,
    },
};
use crate::{
    data::pgsql::postgres::PostgresRepository,
    proto::{
        deploy::DeploymentPlan,
        domain::{DispatchJob, RoutedAdmission},
        error::ControlPlaneError,
    },
    service::{ControlPlane, workflow::build_workflow_plan},
};

fn source_descriptor() -> NativeServiceDescriptor {
    let mut descriptor = vtransform_descriptor();
    descriptor.service_id = ComponentId::declared("valle:docsource").unwrap();
    descriptor.accepts = BTreeSet::from([ContractId::declared("raw").unwrap()]);
    descriptor.emits = BTreeSet::from([ContractId::declared("document").unwrap()]);
    descriptor.required_resources = BTreeSet::new();
    descriptor.catalog = ComponentCatalog::minimal(
        "catalog/docsource",
        "Document source",
        "Emits documents for routing tests.",
        ComponentCatalogKind::Service,
        ComponentExecutionMode::Resident,
        "source",
        "documents",
        &descriptor.accepts,
        &descriptor.emits,
    );
    descriptor
}

fn routed_source(world_id: &str, namespace: &TransformNamespace, transform: &str) -> String {
    format!(
        r#"
system source_docs {{
    version: 1.0.0
    uses: valle:docsource@0.1.0
    lane: service
    reads: [raw]
    writes: [document]
}}
system transform_table {{
    version: 1.0.0
    uses: valle:vtransform@0.1.0
    lane: service
    reads: [document]
    writes: [fact-candidate-v1]
    with: {{
        catalog: {{ postgres_connection_id: transform-catalog }}
        bindings: {{
            transform_table: {{
                space_id: research
                execution_scope: {{ visibility: public }}
                input_contract: document
                output_contract: fact-candidate-v1
                source: {{ store_id: primary, bucket: valle-documents, prefix: sources }}
                clickhouse_connection_id: clickhouse-primary
                transform_namespace: {{ tenant_id: {tenant}, space_id: {space} }}
            }}
        }}
    }}
}}
world {world_id} {{
    version: 1.0.0
    systems: [source_docs@1.0.0, transform_table@1.0.0]
    routes: [
        {{id: docs-to-table, from: source_docs, to: transform_table, contract: document, delivery: direct{transform}}}
    ]
}}
"#,
        tenant = namespace.tenant_id,
        space = namespace.space_id,
    )
}

async fn promote(repository: &PostgresRepository, source: &str) -> DeploymentPlan {
    let (submission, digest, _manifest, deployments) = compile_and_stage_with_services(
        repository,
        source,
        &[source_descriptor(), vtransform_descriptor()],
    )
    .await
    .unwrap();
    mark_healthy(repository, &TestActuator::healthy(), &deployments[0])
        .await
        .unwrap();
    repository
        .promote_manifest_deployments(submission.id, &digest, &deployments)
        .await
        .unwrap();
    deployments.into_iter().next().unwrap()
}

fn document() -> TypedObjectRef {
    TypedObjectRef {
        contract: ContractId::declared("document").unwrap(),
        object: ObjectRef::immutable(
            "primary",
            "valle-documents",
            "sources/routed.csv",
            ContentDigest::blake3(blake3::hash(b"routed").to_hex().to_string()).unwrap(),
            6,
            "text/csv",
        )
        .unwrap(),
    }
}

fn pinned(dispatch: &DispatchJob) -> &TransformRef {
    dispatch
        .envelope
        .job
        .native_service
        .as_ref()
        .and_then(|target| target.transform.as_ref())
        .expect("an admitted transform job carries its pinned revision")
}

#[tokio::test]
#[ignore = "requires VALLED_TEST_DATABASE_URL"]
async fn admission_pins_the_route_definition_and_a_retry_keeps_it() {
    let repository = crate::cli::connect(&connect_url()).await.unwrap();
    let namespace = unique_namespace();
    let world_id = format!("test-routed-{}", Uuid::now_v7().simple());
    let first = register_and_activate(&repository, &namespace, 1, "fact-candidate-v1").await;
    let deployment = promote(
        &repository,
        &routed_source(&world_id, &namespace, &format!(", transform: {TRANSFORM_ID}")),
    )
    .await;
    let plan = build_workflow_plan(&repository, &deployment)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(plan.routes[0].transform_id.as_deref(), Some(TRANSFORM_ID));
    assert!(plan.routes[0].native_service.as_ref().unwrap().transform.is_none());

    let execution = ExecutionContext::public("execution-routed", "trace-routed");
    let workflow = WorkflowState {
        plan: plan.clone(),
        trail: vec![WorkflowCompletion {
            job_id: "upstream-job-1".into(),
            binding_id: "source_docs".into(),
            output_index: 0,
            contract: ContractId::declared("document").unwrap(),
        }],
    };
    let admission = |dispatch_id: &str| RoutedAdmission {
        world_id: world_id.clone(),
        route_id: "docs-to-table".into(),
        dispatch_id: dispatch_id.into(),
        execution: execution.clone(),
        input: document(),
        workflow: workflow.clone(),
    };
    let control = ControlPlane::new(Arc::new(repository.clone()));

    let admitted = control.admit_routed(admission("route-aaaa")).await.unwrap();
    assert_eq!(pinned(&admitted), &first);
    let job = &admitted.envelope.job;
    assert_eq!(job.binding_id, "transform_table");
    assert_eq!(job.idempotency_key, "route-aaaa");
    assert_eq!(job.execution, execution);
    assert_eq!(job.inputs, vec![document()]);
    assert_eq!(job.workflow.as_ref(), Some(&workflow));
    assert_eq!(admitted.envelope.system_id, world_id);

    // Activation moves the catalog pointer after admission.
    let second = register_and_activate(&repository, &namespace, 2, "fact-candidate-v1").await;
    assert_ne!(first.digest, second.digest);

    // Redelivery of the same upstream result returns the original job on its
    // original revision, and creates no second selection.
    let retry = control.admit_routed(admission("route-aaaa")).await.unwrap();
    assert_eq!(retry.dispatch_id, admitted.dispatch_id);
    assert_eq!(pinned(&retry), &first);
    let selections: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM transform_job_selections WHERE world_id = $1")
            .bind(&world_id)
            .fetch_one(repository.pool())
            .await
            .unwrap();
    assert_eq!(selections, 1);

    // A different routed job is admitted on the newly active revision.
    let fresh = control.admit_routed(admission("route-bbbb")).await.unwrap();
    assert_eq!(pinned(&fresh), &second);

    // The router cannot name a route, deployment, trail or contract that the
    // active deployment does not have.
    let mut unknown = admission("route-cccc");
    unknown.route_id = "elsewhere".into();
    assert!(matches!(control.admit_routed(unknown).await, Err(ControlPlaneError::Invalid(_))));
    let mut stale = admission("route-cccc");
    stale.workflow.plan.deployment_id = Uuid::now_v7().to_string();
    assert!(matches!(control.admit_routed(stale).await, Err(ControlPlaneError::Conflict(_))));
    let mut detached = admission("route-cccc");
    detached.workflow.trail.clear();
    assert!(matches!(control.admit_routed(detached).await, Err(ControlPlaneError::Invalid(_))));
    let mut mismatched = admission("route-cccc");
    mismatched.input.contract = ContractId::declared("raw").unwrap();
    assert!(matches!(control.admit_routed(mismatched).await, Err(ControlPlaneError::Invalid(_))));
}

#[tokio::test]
#[ignore = "requires VALLED_TEST_DATABASE_URL"]
async fn a_transform_route_must_name_its_definition() {
    let repository = crate::cli::connect(&connect_url()).await.unwrap();
    let namespace = unique_namespace();
    register_and_activate(&repository, &namespace, 1, "fact-candidate-v1").await;
    for (transform, expected) in [("", "must name"), (", transform: other", "")] {
        let world_id = format!("test-routed-{}", Uuid::now_v7().simple());
        let manifest = valang::compile(
            &routed_source(&world_id, &namespace, transform),
            valang::CompileOptions::system(valang::LanguageProfile::Valle),
        )
        .unwrap();
        let mut deployments = crate::deploy::planner::compile(
            "digest",
            &manifest,
            &super::transform_catalog_test::deployment_config(),
        )
        .unwrap();
        crate::deploy::planner::attach_native_services(
            &manifest,
            &mut deployments,
            &[source_descriptor(), vtransform_descriptor()],
        )
        .unwrap();
        let built = build_workflow_plan(&repository, &deployments[0]).await;
        if expected.is_empty() {
            assert_eq!(built.unwrap().unwrap().routes[0].transform_id.as_deref(), Some("other"));
        } else {
            let error = built.expect_err("a transform route without a definition").to_string();
            assert!(error.contains(expected), "{error}");
        }
    }
}

/// The router-to-admission chain without the broker: Vroster plans the routed
/// result exactly as it would before writing its outbox, Valled parses those
/// bytes as its consumer would, and the same message is delivered again, as
/// after a crash between admission and acknowledgment.
#[tokio::test]
#[ignore = "requires VALLED_TEST_DATABASE_URL"]
async fn a_routed_result_is_admitted_once_however_often_it_is_delivered() {
    use crate::transport::admissions::{Disposition, disposition, parse_admission};
    use valle_core::transport::{PublishedOutput, ResultEnvelope};
    use vroster::workflow::{DispatchPayload, plan_result};

    let repository = crate::cli::connect(&connect_url()).await.unwrap();
    let namespace = unique_namespace();
    let world_id = format!("test-routed-{}", Uuid::now_v7().simple());
    let first = register_and_activate(&repository, &namespace, 1, "fact-candidate-v1").await;
    let deployment = promote(
        &repository,
        &routed_source(&world_id, &namespace, &format!(", transform: {TRANSFORM_ID}")),
    )
    .await;
    let plan = build_workflow_plan(&repository, &deployment)
        .await
        .unwrap()
        .unwrap();
    let execution = ExecutionContext::public("execution-chain", "trace-chain");
    let source_runner = &plan.routes[0].from_tram_id;
    let result = ResultEnvelope {
        schema_version: 1,
        system_id: world_id.clone(),
        tram_id: source_runner.clone(),
        job_id: "upstream-chain-job".into(),
        execution_id: execution.execution_id.clone(),
        trace_id: execution.trace_id.clone(),
        binding_id: "source_docs".into(),
        outputs: vec![PublishedOutput {
            contract: ContractId::declared("document").unwrap(),
            object: document().object,
            emitted_records: 1,
        }],
        execution: Some(execution.clone()),
        workflow: Some(WorkflowState {
            plan: plan.clone(),
            trail: vec![],
        }),
    };
    let deliver = |dispatches: Vec<vroster::workflow::WorkflowDispatch>| {
        assert_eq!(dispatches.len(), 1);
        let dispatch = dispatches.into_iter().next().unwrap();
        assert!(matches!(dispatch.payload, DispatchPayload::Admission(_)));
        let bytes = serde_json::to_vec(&dispatch.payload).unwrap();
        parse_admission(&dispatch.subject, &bytes).unwrap()
    };
    let control = ControlPlane::new(Arc::new(repository.clone()));

    let admitted = control
        .admit_routed(deliver(plan_result(&result, &plan).unwrap()))
        .await;
    assert_eq!(disposition(&admitted), Disposition::Acknowledge);
    let admitted = admitted.unwrap();
    assert_eq!(pinned(&admitted), &first);
    let job = &admitted.envelope.job;
    assert_eq!(job.execution, execution);
    let trail = &job.workflow.as_ref().unwrap().trail;
    assert_eq!(trail.len(), 1);
    assert_eq!(trail[0].job_id, "upstream-chain-job");
    assert_eq!(job.workflow.as_ref().unwrap().plan.deployment_id, deployment.deployment_id.to_string());

    // The acknowledgment was lost: the same message arrives again.
    let redelivered = control
        .admit_routed(deliver(plan_result(&result, &plan).unwrap()))
        .await
        .unwrap();
    assert_eq!(redelivered.dispatch_id, admitted.dispatch_id);

    // The upstream result itself is redelivered after the operator activated
    // a new revision; the logical job and its pin do not change.
    let second = register_and_activate(&repository, &namespace, 2, "fact-candidate-v1").await;
    assert_ne!(second, first);
    let replayed = control
        .admit_routed(deliver(plan_result(&result, &plan).unwrap()))
        .await
        .unwrap();
    assert_eq!(replayed.dispatch_id, admitted.dispatch_id);
    assert_eq!(pinned(&replayed), &first);
    let jobs: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM transform_job_selections WHERE world_id = $1",
    )
    .bind(&world_id)
    .fetch_one(repository.pool())
    .await
    .unwrap();
    assert_eq!(jobs, 1);

    // A request filed on another deployment's subject is refused unread.
    let dispatch = plan_result(&result, &plan).unwrap().remove(0);
    let bytes = serde_json::to_vec(&dispatch.payload).unwrap();
    assert!(parse_admission("valle.deployments.other.admissions", &bytes).is_err());
}
