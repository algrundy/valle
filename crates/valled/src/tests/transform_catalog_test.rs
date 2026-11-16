//! Database-backed tests for the transform catalog and transform-job
//! scheduling. Requires `VALLED_TEST_DATABASE_URL`.

use std::{collections::BTreeSet, sync::Arc};

use uuid::Uuid;
use valle_core::{
    components::{
        ComponentCatalog, ComponentCatalogKind, ComponentExecutionMode, ComponentId,
        ComponentVersion, ContractId,
    },
    context::ExecutionContext,
    jobs::{Job, TypedObjectRef},
    objects::{ContentDigest, ObjectRef},
    services::{
        NativeServiceDescriptor, OciImageReference, SERVICE_CONFIGURATION_SCHEMA_MEDIA_TYPE,
        ServiceHttpEndpoint, ServiceResourceKind, ServiceStartup, TransformNamespace, TransformRef,
    },
};

use super::staged_activation_test::{
    TestActuator, compile_and_stage_with_services, connect_url, mark_healthy,
};
use crate::{
    data::pgsql::{
        pgpieces::transforms::TransformRegistrationOutcome, postgres::PostgresRepository,
    },
    proto::{
        deploy::DeploymentPlan,
        domain::{DispatchJob, ScheduleRequest},
        error::ControlPlaneError,
        transform::deployment_transform_bindings,
    },
    service::ControlPlane,
};

pub(super) const TRANSFORM_ID: &str = "example-table";

pub(super) fn vtransform_descriptor() -> NativeServiceDescriptor {
    let accepts = BTreeSet::from([ContractId::declared("document").unwrap()]);
    let emits = BTreeSet::from([ContractId::declared("fact-candidate-v1").unwrap()]);
    NativeServiceDescriptor {
        runtime_service_id: None,
        service_id: ComponentId::declared("valle:vtransform").unwrap(),
        version: ComponentVersion::declared("0.1.0").unwrap(),
        image: OciImageReference::pinned(
            "registry.local/valle/vtransform",
            ContentDigest::sha256("a".repeat(64)).unwrap(),
        )
        .unwrap(),
        startup: ServiceStartup {
            executable: "vtransform".into(),
            arguments: vec!["serve".into()],
        },
        http: ServiceHttpEndpoint {
            port: 8086,
            liveness_path: "/health/live".into(),
            readiness_path: "/health/ready".into(),
        },
        configuration_schema: ObjectRef::immutable(
            "primary",
            "valle-services",
            "schemas/vtransform/0.1.0/config.schema.json",
            ContentDigest::blake3("b".repeat(64)).unwrap(),
            128,
            SERVICE_CONFIGURATION_SCHEMA_MEDIA_TYPE,
        )
        .unwrap(),
        required_resources: BTreeSet::from([
            ServiceResourceKind::Clickhouse,
            ServiceResourceKind::Postgres,
        ]),
        accepts: accepts.clone(),
        emits: emits.clone(),
        catalog: ComponentCatalog::minimal(
            "catalog/vtransform",
            "Vtransform",
            "Versioned structured-data transforms.",
            ComponentCatalogKind::Service,
            ComponentExecutionMode::Resident,
            "extractor",
            "documents",
            &accepts,
            &emits,
        ),
    }
}

/// A unique catalog tenant, so tests sharing one database never see each
/// other's revisions. Bare alphanumerics keep it a plain Valang word.
pub(super) fn unique_namespace() -> TransformNamespace {
    TransformNamespace {
        tenant_id: format!("t{}", Uuid::now_v7().simple()),
        space_id: "research".into(),
    }
}

pub(super) fn vtransform_source(world_id: &str, namespace: &TransformNamespace) -> String {
    format!(
        r#"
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
    systems: [transform_table@1.0.0]
}}
"#,
        tenant = namespace.tenant_id,
        space = namespace.space_id,
    )
}

pub(super) fn definition(revision: u32, output_contract: &str) -> Vec<u8> {
    format!(
        r#"{{"schema_version":1,"id":"{TRANSFORM_ID}","revision":{revision},"input_contract":"document","output_contract":"{output_contract}","sql":"INSERT INTO candidate_staging SELECT {revision}"}}"#
    )
    .into_bytes()
}

pub(super) async fn register_and_activate(
    repository: &PostgresRepository,
    namespace: &TransformNamespace,
    revision: u32,
    output_contract: &str,
) -> TransformRef {
    let registration = repository
        .register_transform(
            namespace,
            &definition(revision, output_contract),
            "test-operator",
        )
        .await
        .unwrap();
    repository
        .activate_transform(namespace, TRANSFORM_ID, revision, "test-operator")
        .await
        .unwrap();
    registration.reference
}

/// Stages, health-verifies, and promotes one vtransform world.
pub(super) async fn promote_vtransform_world(
    repository: &PostgresRepository,
    world_id: &str,
    namespace: &TransformNamespace,
) -> DeploymentPlan {
    let (submission, digest, _manifest, deployments) = compile_and_stage_with_services(
        repository,
        &vtransform_source(world_id, namespace),
        &[vtransform_descriptor()],
    )
    .await
    .unwrap();
    let actuator = TestActuator::healthy();
    mark_healthy(repository, &actuator, &deployments[0])
        .await
        .unwrap();
    repository
        .promote_manifest_deployments(submission.id, &digest, &deployments)
        .await
        .unwrap();
    deployments.into_iter().next().unwrap()
}

fn input(name: &str) -> TypedObjectRef {
    TypedObjectRef {
        contract: ContractId::declared("document").unwrap(),
        object: ObjectRef::immutable(
            "primary",
            "valle-documents",
            format!("sources/{name}"),
            ContentDigest::blake3(blake3::hash(name.as_bytes()).to_hex().to_string()).unwrap(),
            10,
            "text/csv",
        )
        .unwrap(),
    }
}

fn request(world_id: &str, key: &str, input_name: &str) -> ScheduleRequest {
    ScheduleRequest {
        execution: ExecutionContext::public(Uuid::now_v7().to_string(), "trace-1"),
        world_id: world_id.into(),
        system_id: "transform_table".into(),
        inputs: vec![input(input_name)],
        idempotency_key: key.into(),
        transform_id: Some(TRANSFORM_ID.into()),
    }
}

fn pinned(dispatch: &DispatchJob) -> &TransformRef {
    dispatch
        .envelope
        .job
        .native_service
        .as_ref()
        .and_then(|target| target.transform.as_ref())
        .expect("a transform job carries its pinned revision")
}

async fn stored_job(repository: &PostgresRepository, dispatch: &DispatchJob) -> Job {
    let payload: sqlx::types::Json<Job> =
        sqlx::query_scalar("SELECT payload FROM jobs WHERE id = $1")
            .bind(dispatch.dispatch_id)
            .fetch_one(repository.pool())
            .await
            .unwrap();
    payload.0
}

#[tokio::test]
#[ignore = "requires VALLED_TEST_DATABASE_URL"]
async fn revisions_are_immutable_and_activation_reverifies_their_metadata() {
    let repository = crate::cli::connect(&connect_url()).await.unwrap();
    let namespace = unique_namespace();
    assert_eq!(
        repository
            .transform_catalog_generation(&namespace)
            .await
            .unwrap(),
        None
    );

    let first = repository
        .register_transform(&namespace, &definition(1, "fact-candidate-v1"), "op")
        .await
        .unwrap();
    assert_eq!(first.outcome, TransformRegistrationOutcome::Created);
    assert_eq!(first.reference.revision, 1);
    assert_eq!(
        first.reference.digest.hex(),
        blake3::hash(&definition(1, "fact-candidate-v1"))
            .to_hex()
            .as_str()
    );

    // Same bytes: a no-op. Same id and revision, different bytes: refused.
    let again = repository
        .register_transform(&namespace, &definition(1, "fact-candidate-v1"), "op")
        .await
        .unwrap();
    assert_eq!(again.outcome, TransformRegistrationOutcome::Unchanged);
    let mut altered = definition(1, "fact-candidate-v1");
    altered.push(b'\n');
    let error = repository
        .register_transform(&namespace, &altered, "op")
        .await
        .unwrap_err();
    assert!(error.to_string().contains("immutable"), "{error}");

    // Nothing is active until an operator activates it.
    assert!(matches!(
        repository
            .resolve_active_transform(&namespace, TRANSFORM_ID)
            .await,
        Err(ControlPlaneError::TransformUnavailable(_))
    ));
    assert!(matches!(
        repository
            .activate_transform(&namespace, TRANSFORM_ID, 9, "op")
            .await,
        Err(ControlPlaneError::TransformUnavailable(_))
    ));
    let generation = repository
        .transform_catalog_generation(&namespace)
        .await
        .unwrap()
        .unwrap();
    repository
        .activate_transform(&namespace, TRANSFORM_ID, 1, "op")
        .await
        .unwrap();
    assert!(
        repository
            .transform_catalog_generation(&namespace)
            .await
            .unwrap()
            .unwrap()
            > generation,
        "activation must bump the catalog generation"
    );
    let active = repository
        .resolve_active_transform(&namespace, TRANSFORM_ID)
        .await
        .unwrap();
    assert_eq!(active.reference, first.reference);

    // A row written around Valled whose declared contracts disagree with its
    // bytes cannot become active.
    let bytes = definition(2, "fact-candidate-v1");
    sqlx::query(
        "INSERT INTO transform_revisions (tenant_id, space_id, transform_id, revision, digest, \
         definition, input_contract, output_contract, registered_by) \
         VALUES ($1, $2, $3, 2, $4, $5, 'document', 'something-else', 'tamper')",
    )
    .bind(&namespace.tenant_id)
    .bind(&namespace.space_id)
    .bind(TRANSFORM_ID)
    .bind(blake3::hash(&bytes).to_hex().to_string())
    .bind(&bytes)
    .execute(repository.pool())
    .await
    .unwrap();
    let error = repository
        .activate_transform(&namespace, TRANSFORM_ID, 2, "op")
        .await
        .unwrap_err();
    assert!(error.to_string().contains("declared metadata"), "{error}");
    assert_eq!(
        repository
            .resolve_active_transform(&namespace, TRANSFORM_ID)
            .await
            .unwrap()
            .reference
            .revision,
        1
    );

    // Stored revisions cannot be rewritten or removed.
    for statement in [
        "UPDATE transform_revisions SET output_contract = 'x' WHERE tenant_id = $1",
        "DELETE FROM transform_revisions WHERE tenant_id = $1",
    ] {
        assert!(
            sqlx::query(statement)
                .bind(&namespace.tenant_id)
                .execute(repository.pool())
                .await
                .is_err(),
            "{statement}"
        );
    }
}

#[tokio::test]
#[ignore = "requires VALLED_TEST_DATABASE_URL"]
async fn deployment_preflight_requires_an_active_compatible_transform() {
    let repository = crate::cli::connect(&connect_url()).await.unwrap();
    let namespace = unique_namespace();
    let manifest = valang::compile(
        &vtransform_source("preflight-world", &namespace),
        valang::CompileOptions::system(valang::LanguageProfile::Valle),
    )
    .unwrap();
    let mut deployments =
        crate::deploy::planner::compile("manifest", &manifest, &deployment_config()).unwrap();
    crate::deploy::planner::attach_native_services(
        &manifest,
        &mut deployments,
        &[vtransform_descriptor()],
    )
    .unwrap();
    let bindings = deployment_transform_bindings(&deployments[0]).unwrap();

    // Missing: nothing registered in the namespace.
    assert!(matches!(
        repository.preflight_transform_bindings(&bindings).await,
        Err(ControlPlaneError::TransformUnavailable(_))
    ));
    // Registered but not active.
    repository
        .register_transform(&namespace, &definition(1, "fact-candidate-v1"), "op")
        .await
        .unwrap();
    assert!(
        repository
            .preflight_transform_bindings(&bindings)
            .await
            .is_err()
    );
    // Active but incompatible with the binding's contracts.
    register_and_activate(&repository, &namespace, 2, "unrelated-output").await;
    assert!(
        repository
            .preflight_transform_bindings(&bindings)
            .await
            .is_err()
    );
    // Active in another namespace does not count.
    register_and_activate(&repository, &unique_namespace(), 1, "fact-candidate-v1").await;
    assert!(
        repository
            .preflight_transform_bindings(&bindings)
            .await
            .is_err()
    );
    // Active and compatible.
    repository
        .activate_transform(&namespace, TRANSFORM_ID, 1, "op")
        .await
        .unwrap();
    repository
        .preflight_transform_bindings(&bindings)
        .await
        .unwrap();
}

pub(super) fn deployment_config() -> crate::proto::deploy::DeploymentConfig {
    crate::proto::deploy::DeploymentConfig {
        worker_image: "registry.local/vworker:dev".into(),
        plan_bucket: "valle-plans".into(),
        minio_endpoint: "http://unused".into(),
        minio_region: "us-east-1".into(),
        minio_access_key: "development".into(),
        minio_secret_key: "development".into(),
        minio_allow_http: true,
    }
}

#[tokio::test]
#[ignore = "requires VALLED_TEST_DATABASE_URL"]
async fn a_service_job_pins_the_active_digest_without_a_component_release() {
    let repository = crate::cli::connect(&connect_url()).await.unwrap();
    let namespace = unique_namespace();
    let world_id = format!("test-transform-schedule-{}", Uuid::now_v7());
    let active = register_and_activate(&repository, &namespace, 1, "fact-candidate-v1").await;
    let deployment = promote_vtransform_world(&repository, &world_id, &namespace).await;
    let control = ControlPlane::new(Arc::new(repository.clone()));

    // No `component_releases` row exists for `valle:vtransform`: the service
    // lane resolves its authority from the promoted deployment instead.
    let dispatch = control
        .schedule(request(&world_id, "job-1", "a.csv"))
        .await
        .unwrap();
    let job = &dispatch.envelope.job;
    assert!(
        job.descriptor_ref.is_none(),
        "no fabricated WASM descriptor"
    );
    let target = job.native_service.as_ref().unwrap();
    assert_eq!(target.service_id.as_str(), "valle:vtransform");
    assert_eq!(target.version.as_str(), "0.1.0");
    assert_eq!(pinned(&dispatch), &active);
    assert_eq!(
        dispatch.subject,
        crate::deploy::names::runner_input_subject(deployment.deployment_id, "transform_table")
    );

    // Job, outbox message, and selection were written together.
    assert_eq!(stored_job(&repository, &dispatch).await, *job);
    let (selected_digest, outbox): (String, i64) = sqlx::query_as(
        "SELECT selection.digest, \
                (SELECT COUNT(*) FROM dispatch_outbox WHERE job_id = selection.job_id) \
         FROM transform_job_selections AS selection WHERE job_id = $1",
    )
    .bind(dispatch.dispatch_id)
    .fetch_one(repository.pool())
    .await
    .unwrap();
    assert_eq!(selected_digest, active.digest.hex());
    assert_eq!(outbox, 1);
    // The NATS payload names a transform; it never carries SQL.
    let payload = serde_json::to_string(&dispatch.envelope).unwrap();
    assert!(!payload.contains("INSERT INTO"), "{payload}");
}

#[tokio::test]
#[ignore = "requires VALLED_TEST_DATABASE_URL"]
async fn activation_after_queueing_never_moves_a_queued_job_or_its_replay() {
    let repository = crate::cli::connect(&connect_url()).await.unwrap();
    let namespace = unique_namespace();
    let world_id = format!("test-transform-replay-{}", Uuid::now_v7());
    let first = register_and_activate(&repository, &namespace, 1, "fact-candidate-v1").await;
    promote_vtransform_world(&repository, &world_id, &namespace).await;
    let control = ControlPlane::new(Arc::new(repository.clone()));

    let queued = control
        .schedule(request(&world_id, "replayed-key", "a.csv"))
        .await
        .unwrap();
    assert_eq!(pinned(&queued), &first);

    // The operator activates revision 2 after the job was queued.
    let second = register_and_activate(&repository, &namespace, 2, "fact-candidate-v1").await;
    assert_ne!(first.digest, second.digest);

    // The queued job is untouched.
    let stored = stored_job(&repository, &queued).await;
    assert_eq!(
        stored.native_service.unwrap().transform.unwrap(),
        first.clone()
    );
    // ...and still resolvable by its exact digest for a retry.
    assert_eq!(
        repository
            .resolve_transform_digest(&namespace, &first.digest)
            .await
            .unwrap()
            .reference,
        first
    );

    // A replay of the same key, even with fresh execution ids, returns the
    // original dispatch on its original digest.
    let replay = control
        .schedule(request(&world_id, "replayed-key", "a.csv"))
        .await
        .unwrap();
    assert_eq!(replay.dispatch_id, queued.dispatch_id);
    assert_eq!(pinned(&replay), &first);
    let jobs: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM transform_job_selections WHERE world_id = $1")
            .bind(&world_id)
            .fetch_one(repository.pool())
            .await
            .unwrap();
    assert_eq!(jobs, 1);

    // The same key with different inputs is a conflict, not a new job.
    assert!(matches!(
        control
            .schedule(request(&world_id, "replayed-key", "b.csv"))
            .await,
        Err(ControlPlaneError::JobIdempotencyConflict { .. })
    ));

    // A new key picks up the newly active revision.
    let fresh = control
        .schedule(request(&world_id, "fresh-key", "a.csv"))
        .await
        .unwrap();
    assert_eq!(pinned(&fresh), &second);
}

#[tokio::test]
#[ignore = "requires VALLED_TEST_DATABASE_URL"]
async fn a_transform_job_cannot_reach_outside_its_binding() {
    let repository = crate::cli::connect(&connect_url()).await.unwrap();
    let namespace = unique_namespace();
    let world_id = format!("test-transform-authority-{}", Uuid::now_v7());
    register_and_activate(&repository, &namespace, 1, "fact-candidate-v1").await;
    promote_vtransform_world(&repository, &world_id, &namespace).await;
    let control = ControlPlane::new(Arc::new(repository.clone()));

    // An id that exists only in another namespace is unavailable here.
    let elsewhere = unique_namespace();
    let other = repository
        .register_transform(
            &elsewhere,
            br#"{"schema_version":1,"id":"other-table","revision":1,"input_contract":"document","output_contract":"fact-candidate-v1","sql":"SELECT 1"}"#,
            "op",
        )
        .await
        .unwrap();
    repository
        .activate_transform(&elsewhere, "other-table", 1, "op")
        .await
        .unwrap();
    let mut foreign = request(&world_id, "foreign", "a.csv");
    foreign.transform_id = Some(other.reference.id);
    assert!(matches!(
        control.schedule(foreign).await,
        Err(ControlPlaneError::TransformUnavailable(_))
    ));

    // A transform service job must select a transform.
    let mut unselected = request(&world_id, "unselected", "a.csv");
    unselected.transform_id = None;
    assert!(control.schedule(unselected).await.is_err());

    // The active revision must match the binding's contracts.
    register_and_activate(&repository, &namespace, 2, "unrelated-output").await;
    assert!(matches!(
        control
            .schedule(request(&world_id, "incompatible", "a.csv"))
            .await,
        Err(ControlPlaneError::TransformUnavailable(_))
    ));

    // Nothing was queued by any refused request.
    let jobs: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM transform_job_selections WHERE world_id = $1")
            .bind(&world_id)
            .fetch_one(repository.pool())
            .await
            .unwrap();
    assert_eq!(jobs, 0);
}
