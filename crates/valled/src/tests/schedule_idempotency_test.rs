//! Ordinary (non-transform) scheduled jobs are idempotent by key, and the
//! workflow plan a routed job carries is exactly the one `valled
//! workflow-plan` exports for Vroster. Requires `VALLED_TEST_DATABASE_URL`.

use std::{collections::BTreeSet, sync::Arc};

use uuid::Uuid;
use valle_core::{
    components::{
        ComponentCatalog, ComponentCatalogKind, ComponentExecutionMode, ComponentId,
        ComponentVersion, ContractId,
    },
    context::ExecutionContext,
    jobs::TypedObjectRef,
    objects::{ContentDigest, ObjectRef},
    services::{
        NativeServiceDescriptor, OciImageReference, SERVICE_CONFIGURATION_SCHEMA_MEDIA_TYPE,
        ServiceHttpEndpoint, ServiceResourceKind, ServiceStartup,
    },
    workflow::WorkflowPlan,
};

use super::staged_activation_test::{
    TestActuator, compile_and_stage_with_services, connect_url, mark_healthy,
};
use crate::{
    proto::{domain::ScheduleRequest, error::ControlPlaneError},
    service::{
        ControlPlane,
        workflow::{WorkflowReadinessCheck, build_workflow_plan},
    },
};

const WORLD: &str = include_str!("../../examples/ch-robinson/ch-robinson.val");

fn descriptor(id: &str, port: u16, accepts: &str, emits: &str) -> NativeServiceDescriptor {
    let accepts = BTreeSet::from([ContractId::declared(accepts).unwrap()]);
    let emits = BTreeSet::from([ContractId::declared(emits).unwrap()]);
    NativeServiceDescriptor {
        runtime_service_id: None,
        service_id: ComponentId::declared(id).unwrap(),
        version: ComponentVersion::declared("0.2.0").unwrap(),
        image: OciImageReference::pinned(
            format!("localhost:5000/{id}"),
            ContentDigest::sha256("a".repeat(64)).unwrap(),
        )
        .unwrap(),
        startup: ServiceStartup {
            executable: "serve".into(),
            arguments: vec![],
        },
        http: ServiceHttpEndpoint {
            port,
            liveness_path: "/health/live".into(),
            readiness_path: "/health/ready".into(),
        },
        configuration_schema: ObjectRef::immutable(
            "primary",
            "valle-components",
            format!("schemas/{id}.json"),
            ContentDigest::blake3("b".repeat(64)).unwrap(),
            128,
            SERVICE_CONFIGURATION_SCHEMA_MEDIA_TYPE,
        )
        .unwrap(),
        required_resources: BTreeSet::from([ServiceResourceKind::Minio]),
        accepts: accepts.clone(),
        emits: emits.clone(),
        catalog: ComponentCatalog::minimal(
            format!("catalog/{id}"),
            id,
            "test",
            ComponentCatalogKind::Service,
            ComponentExecutionMode::Resident,
            "extractor",
            "documents",
            &accepts,
            &emits,
        ),
    }
}

struct Ready;
#[async_trait::async_trait]
impl WorkflowReadinessCheck for Ready {
    async fn check_ready(&self, _: &WorkflowPlan) -> Result<(), ControlPlaneError> {
        Ok(())
    }
}

fn request(world_id: &str, key: &str, name: &str) -> ScheduleRequest {
    ScheduleRequest {
        // Fresh execution ids on every call: a retry may carry new ones.
        execution: ExecutionContext::public(Uuid::now_v7().to_string(), Uuid::now_v7().to_string()),
        world_id: world_id.into(),
        system_id: "vextract".into(),
        inputs: vec![TypedObjectRef {
            contract: ContractId::declared("document.pdf").unwrap(),
            object: ObjectRef::immutable(
                "primary",
                "valle-evidence",
                format!("sources/blake3/{name}.pdf"),
                ContentDigest::blake3(blake3::hash(name.as_bytes()).to_hex().to_string()).unwrap(),
                10,
                "application/pdf",
            )
            .unwrap(),
        }],
        idempotency_key: key.into(),
        transform_id: None,
    }
}

#[tokio::test]
#[ignore = "requires VALLED_TEST_DATABASE_URL"]
async fn a_repeated_key_returns_the_original_dispatch_with_the_exported_plan() {
    let repository = crate::cli::connect(&connect_url()).await.unwrap();
    let world_id = format!("test-chr-{}", Uuid::now_v7().simple());
    let source = WORLD.replace("world ch-robinson-complaint", &format!("world {world_id}"));
    let (submission, digest, _, deployments) = compile_and_stage_with_services(
        &repository,
        &source,
        &[
            descriptor("sact.vextract", 8083, "document.pdf", "document-text-v1"),
            descriptor(
                "sact.vprose",
                8087,
                "document-text-v1",
                "prose-observations-v1",
            ),
        ],
    )
    .await
    .unwrap();
    mark_healthy(&repository, &TestActuator::healthy(), &deployments[0])
        .await
        .unwrap();
    repository
        .promote_manifest_deployments(submission.id, &digest, &deployments)
        .await
        .unwrap();

    let control = ControlPlane::new(Arc::new(repository.clone())).with_readiness(Arc::new(Ready));
    let first = control
        .schedule(request(&world_id, "complaint-1", "a"))
        .await
        .unwrap();
    let replay = control
        .schedule(request(&world_id, "complaint-1", "a"))
        .await
        .unwrap();
    assert_eq!(replay.dispatch_id, first.dispatch_id);
    assert_eq!(replay.envelope, first.envelope);
    let outbox: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM scheduled_job_idempotency s \
         JOIN dispatch_outbox o ON o.job_id = s.job_id WHERE s.world_id = $1",
    )
    .bind(&world_id)
    .fetch_one(repository.pool())
    .await
    .unwrap();
    assert_eq!(outbox, 1);

    // Same key, different input: a conflict, never a second job.
    assert!(matches!(
        control
            .schedule(request(&world_id, "complaint-1", "b"))
            .await,
        Err(ControlPlaneError::JobIdempotencyConflict { .. })
    ));
    // A new key is new work.
    let other = control
        .schedule(request(&world_id, "complaint-2", "a"))
        .await
        .unwrap();
    assert_ne!(other.dispatch_id, first.dispatch_id);

    // The plan stamped into the job is exactly what the export command prints.
    let active = repository
        .resolve_active_deployment_plan(&world_id)
        .await
        .unwrap()
        .unwrap();
    let exported = build_workflow_plan(&repository, &active)
        .await
        .unwrap()
        .unwrap();
    let carried = first.envelope.job.workflow.as_ref().unwrap();
    assert_eq!(carried.plan, exported);
    assert!(carried.trail.is_empty());
    assert_eq!(exported.routes.len(), 1);
    assert_eq!(exported.routes[0].to_tram_id, "vprose");
    assert_eq!(
        exported.routes[0]
            .native_service
            .as_ref()
            .unwrap()
            .service_id
            .as_str(),
        "sact.vprose"
    );
}
