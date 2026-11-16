//! Actuator tests driven by a fake `kubectl`.
//!
//! Nothing here needs a cluster: the process boundary is injected, so these
//! exercise exactly what Valled sends and how it reads what comes back.

use std::{
    collections::{BTreeMap, HashSet},
    sync::Mutex,
    time::Duration,
};

use async_trait::async_trait;
use serde_json::{Value, json};
use uuid::Uuid;
use valang::{CompileOptions, LanguageProfile};
use valle_core::{
    components::{
        ComponentCatalog, ComponentCatalogKind, ComponentExecutionMode, ComponentId,
        ComponentVersion, ContractId,
    },
    objects::{ContentDigest, ObjectRef},
    services::{
        NativeServiceDescriptor, OciImageReference, SERVICE_CONFIGURATION_SCHEMA_MEDIA_TYPE,
        ServiceHttpEndpoint, ServiceResourceKind, ServiceStartup,
    },
};

use super::{
    actuate::Workloads,
    client::{CommandOutput, KubernetesCommandRunner},
    config::K3sRuntimeConfig,
};
use crate::{
    deploy::{
        kubernetes::{KubernetesConfig, render},
        names::{runner_config_map_name, runner_workload_name},
        runtime::{RunnerHealth, RunnerObservationStatus, RunnerTarget},
    },
    proto::deploy::{DeploymentConfig, DeploymentPlan},
};

// ---------------------------------------------------------------------
// A fake cluster behind a fake `kubectl`
// ---------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
struct Call {
    arguments: Vec<String>,
    stdin: Option<Value>,
}

impl Call {
    fn verb(&self) -> &str {
        self.arguments.first().map(String::as_str).unwrap_or("")
    }
}

#[derive(Default)]
struct FakeCluster {
    /// `(kind, name)` to object, mirroring how `kubectl` addresses things.
    objects: BTreeMap<(String, String), Value>,
    pods: Vec<Value>,
    /// When set, every `rollout status` fails with this text.
    rollout_failure: Option<String>,
    /// When true, an applied Deployment immediately reports itself complete
    /// and grows the pods it asked for, the way a working cluster would.
    settles_applies: bool,
}

struct FakeKubectl {
    cluster: Mutex<FakeCluster>,
    calls: Mutex<Vec<Call>>,
}

impl FakeKubectl {
    fn new(cluster: FakeCluster) -> Self {
        Self {
            cluster: Mutex::new(cluster),
            calls: Mutex::new(Vec::new()),
        }
    }

    fn working() -> Self {
        Self::new(FakeCluster {
            settles_applies: true,
            ..Default::default()
        })
    }

    fn calls(&self) -> Vec<Call> {
        self.calls.lock().unwrap().clone()
    }

    fn calls_with(&self, verb: &str) -> Vec<Call> {
        self.calls()
            .into_iter()
            .filter(|call| call.verb() == verb)
            .collect()
    }
}

#[async_trait]
impl KubernetesCommandRunner for FakeKubectl {
    async fn run(
        &self,
        arguments: &[String],
        stdin: Option<&[u8]>,
    ) -> anyhow::Result<CommandOutput> {
        let stdin = stdin.map(|bytes| serde_json::from_slice::<Value>(bytes).unwrap());
        self.calls.lock().unwrap().push(Call {
            arguments: arguments.to_vec(),
            stdin: stdin.clone(),
        });
        // Every namespaced call must say which namespace it means rather
        // than inheriting whatever context `kubectl` happens to have.
        assert!(
            arguments.iter().any(|argument| argument == "--namespace"),
            "`{}` did not name a namespace",
            arguments.join(" ")
        );

        let mut cluster = self.cluster.lock().unwrap();
        let output = match arguments[0].as_str() {
            "get" => get(&cluster, arguments),
            "apply" => {
                apply(
                    &mut cluster,
                    stdin.as_ref().expect("apply needs a document"),
                );
                success("")
            }
            "patch" => {
                patch(&mut cluster, arguments);
                success("")
            }
            "delete" => success(&delete(&mut cluster, arguments)),
            "rollout" => match &cluster.rollout_failure {
                Some(reason) => CommandOutput {
                    success: false,
                    stdout: String::new(),
                    stderr: reason.clone(),
                },
                None => success(""),
            },
            other => panic!("the fake kubectl was asked for an unexpected verb `{other}`"),
        };
        Ok(output)
    }
}

fn success(stdout: &str) -> CommandOutput {
    CommandOutput {
        success: true,
        stdout: stdout.to_owned(),
        stderr: String::new(),
    }
}

fn flag<'a>(arguments: &'a [String], name: &str) -> Option<&'a str> {
    arguments
        .iter()
        .position(|argument| argument == name)
        .and_then(|index| arguments.get(index + 1))
        .map(String::as_str)
}

fn matches_selector(object: &Value, selector: &str) -> bool {
    selector
        .split(',')
        .filter(|term| !term.is_empty())
        .all(|term| {
            let (key, value) = term
                .split_once('=')
                .expect("a selector term is `key=value`");
            object
                .pointer("/metadata/labels")
                .and_then(|labels| labels.get(key))
                .and_then(Value::as_str)
                == Some(value)
        })
}

fn get(cluster: &FakeCluster, arguments: &[String]) -> CommandOutput {
    let target = arguments[1].as_str();
    if target == "pods" {
        let selector = flag(arguments, "--selector").unwrap_or_default();
        let items = cluster
            .pods
            .iter()
            .filter(|pod| matches_selector(pod, selector))
            .cloned()
            .collect::<Vec<_>>();
        return success(&json!({"kind": "List", "items": items}).to_string());
    }

    if let Some(selector) = flag(arguments, "--selector") {
        let kinds = target.split(',').collect::<Vec<_>>();
        let items = cluster
            .objects
            .iter()
            .filter(|((kind, _), object)| {
                kinds.contains(&kind.as_str()) && matches_selector(object, selector)
            })
            .map(|(_, object)| object.clone())
            .collect::<Vec<_>>();
        return success(&json!({"kind": "List", "items": items}).to_string());
    }

    let name = arguments[2].as_str();
    match cluster.objects.get(&(target.to_owned(), name.to_owned())) {
        Some(object) => success(&object.to_string()),
        // `--ignore-not-found` prints nothing and exits zero.
        None => success(""),
    }
}

fn apply(cluster: &mut FakeCluster, document: &Value) {
    let items = match document.get("items").and_then(Value::as_array) {
        Some(items) => items.clone(),
        None => vec![document.clone()],
    };
    for item in items {
        let kind = item["kind"].as_str().unwrap().to_ascii_lowercase();
        let name = item["metadata"]["name"].as_str().unwrap().to_owned();
        let previous = cluster.objects.get(&(kind.clone(), name.clone())).cloned();
        let mut stored = item.clone();
        if kind == "deployment" {
            let replicas = stored["spec"]["replicas"].as_u64().unwrap_or(0) as u32;
            let specification_changed = previous
                .as_ref()
                .is_none_or(|current| current["spec"] != stored["spec"]);
            let previous_generation = previous
                .as_ref()
                .and_then(|current| current["metadata"]["generation"].as_u64())
                .unwrap_or(0);
            let generation = previous_generation + u64::from(specification_changed);
            stored["metadata"]["generation"] = json!(generation.max(1));
            if cluster.settles_applies && specification_changed {
                settle(cluster, &stored, replicas);
                stored["status"] = json!({
                    "observedGeneration": generation.max(1),
                    "replicas": replicas,
                    "readyReplicas": replicas,
                });
            } else if let Some(previous) = &previous {
                stored["status"] = previous["status"].clone();
            }
        }
        cluster.objects.insert((kind, name), stored);
    }
}

/// Grows the pods an applied Deployment asked for, replacing whatever the
/// previous specification had running for that runner.
fn settle(cluster: &mut FakeCluster, workload: &Value, replicas: u32) {
    let labels = workload["spec"]["template"]["metadata"]["labels"].clone();
    let deployment_id = labels["valle.dev/deployment-id"]
        .as_str()
        .unwrap()
        .to_owned();
    // Only runner workloads grow observed pods; the router has no runner id.
    let Some(runner_id) = labels["valle.dev/runner-id"].as_str().map(str::to_owned) else {
        return;
    };
    let containers = workload["spec"]["template"]["spec"]["containers"]
        .as_array()
        .map(Vec::len)
        .unwrap_or(1);
    cluster.pods.retain(|pod| {
        pod.pointer("/metadata/labels/valle.dev~1deployment-id")
            .and_then(Value::as_str)
            != Some(deployment_id.as_str())
            || pod
                .pointer("/metadata/labels/valle.dev~1runner-id")
                .and_then(Value::as_str)
                != Some(runner_id.as_str())
    });
    let name = workload["metadata"]["name"].as_str().unwrap();
    for ordinal in 0..replicas {
        cluster.pods.push(pod(
            &labels,
            &format!("{name}-{ordinal:02}"),
            &format!("uid-{runner_id}-{ordinal}"),
            true,
            containers,
        ));
    }
}

fn pod(labels: &Value, name: &str, uid: &str, ready: bool, containers: usize) -> Value {
    json!({
        "kind": "Pod",
        "metadata": {"name": name, "uid": uid, "labels": labels},
        "status": {
            "conditions": [{"type": "Ready", "status": if ready {"True"} else {"False"}}],
            "containerStatuses": (0..containers)
                .map(|index| json!({"name": format!("c{index}"), "ready": ready}))
                .collect::<Vec<_>>(),
        }
    })
}

fn patch(cluster: &mut FakeCluster, arguments: &[String]) {
    let kind = arguments[1].to_ascii_lowercase();
    let name = arguments[2].clone();
    let body: Value = serde_json::from_str(flag(arguments, "--patch").unwrap()).unwrap();
    let replicas = body["spec"]["replicas"].as_u64().unwrap() as u32;
    let stored = cluster
        .objects
        .get_mut(&(kind, name))
        .expect("the fake kubectl was asked to patch something that does not exist");
    stored["spec"]["replicas"] = json!(replicas);
    stored["status"]["readyReplicas"] = json!(replicas);
}

fn delete(cluster: &mut FakeCluster, arguments: &[String]) -> String {
    let kinds = arguments[1]
        .split(',')
        .map(str::to_owned)
        .collect::<Vec<_>>();
    let selector = flag(arguments, "--selector").unwrap();
    let doomed = cluster
        .objects
        .iter()
        .filter(|((kind, _), object)| kinds.contains(kind) && matches_selector(object, selector))
        .map(|((kind, name), _)| (kind.clone(), name.clone()))
        .collect::<Vec<_>>();
    for key in &doomed {
        cluster.objects.remove(key);
    }
    doomed
        .iter()
        .map(|(kind, name)| format!("{kind}.apps/{name}"))
        .collect::<Vec<_>>()
        .join("\n")
}

// ---------------------------------------------------------------------
// Fixtures
// ---------------------------------------------------------------------

fn kubernetes_config() -> KubernetesConfig {
    KubernetesConfig {
        namespace: "valle".into(),
        minio_secret: "valle-minio".into(),
        runtime_secret: "valle-worker-runtime".into(),
        minio_endpoint: "http://minio:9000".into(),
        minio_region: "us-east-1".into(),
        minio_allow_http: true,
        minio_read_routes: "primary:valle-plans".into(),
        minio_output_bucket: "valle-results".into(),
        nats_url: "nats://nats:4222".into(),
    }
}

fn runtime_config() -> K3sRuntimeConfig {
    K3sRuntimeConfig {
        kubectl_binary: "kubectl".into(),
        namespace: "valle".into(),
        rollout_timeout: Duration::from_secs(90),
        health_poll: Duration::from_millis(1_000),
        shutdown_grace: Duration::from_secs(30),
        stream_max_age: Duration::from_secs(86_400),
        control_nats_url: "nats://127.0.0.1:4222".into(),
        kubernetes: kubernetes_config(),
        router: None,
    }
}

fn deployment_config() -> DeploymentConfig {
    DeploymentConfig {
        worker_image: "registry.local/vworker:dev".into(),
        plan_bucket: "valle-plans".into(),
        minio_endpoint: "http://unused".into(),
        minio_region: "us-east-1".into(),
        minio_access_key: "development".into(),
        minio_secret_key: "development".into(),
        minio_allow_http: true,
    }
}

fn fact_store_descriptor() -> anyhow::Result<NativeServiceDescriptor> {
    let accepts = std::collections::BTreeSet::from([ContractId::declared("facts")?]);
    let emits = std::collections::BTreeSet::new();
    Ok(NativeServiceDescriptor {
        runtime_service_id: None,
        service_id: ComponentId::declared("valle:fact-store")?,
        version: ComponentVersion::declared("1.0.0")?,
        image: OciImageReference::pinned(
            "registry.local/valle/fact-store",
            ContentDigest::sha256("b".repeat(64))?,
        )?,
        startup: ServiceStartup {
            executable: "fact-store".into(),
            arguments: vec!["serve".into()],
        },
        http: ServiceHttpEndpoint {
            port: 8080,
            liveness_path: "/health/live".into(),
            readiness_path: "/health/ready".into(),
        },
        configuration_schema: ObjectRef::immutable(
            "primary",
            "valle-services",
            "schemas/fact-store/1.0.0/config.schema.json",
            ContentDigest::blake3("c".repeat(64))?,
            128,
            SERVICE_CONFIGURATION_SCHEMA_MEDIA_TYPE,
        )?,
        required_resources: std::collections::BTreeSet::from([ServiceResourceKind::Postgres]),
        accepts: accepts.clone(),
        emits: emits.clone(),
        catalog: ComponentCatalog::minimal(
            "catalog/fact-store",
            "Fact store",
            "Stores facts through a deployment-pinned backend.",
            ComponentCatalogKind::Service,
            ComponentExecutionMode::Resident,
            "writer",
            "facts",
            &accepts,
            &emits,
        ),
    })
}

const MIXED_LANE_WORLD: &str = r#"
component raw {
    version: 1.0.0
    schema: "valle:raw@1"
}
component processed {
    version: 1.0.0
    schema: "valle:processed@1"
}
system worker {
    version: 1.0.0
    uses: valle:raw@1.0.0
    match: { all: [raw] }
    reads: [raw]
    writes: [processed]
    run-on: worker
}
system fact-store {
    version: 1.0.0
    uses: valle:fact-store@1.0.0
    lane: service
    reads: [facts]
}
world demo {
    version: 1.0.0
    systems: [worker@1.0.0, fact-store@1.0.0]
}
"#;

const SYSTEM_WORLD: &str = r#"
component raw {
    version: 1.0.0
    schema: "valle:raw@1"
}
component processed {
    version: 1.0.0
    schema: "valle:processed@1"
}
system worker {
    version: 1.0.0
    uses: valle:raw@1.0.0
    match: { all: [raw] }
    reads: [raw]
    writes: [processed]
    run-on: worker
}
world demo {
    version: 1.0.0
    systems: [worker@1.0.0]
}
"#;

fn plan(source: &str) -> DeploymentPlan {
    let manifest = valang::compile(source, CompileOptions::system(LanguageProfile::Valle)).unwrap();
    let mut deployments =
        crate::deploy::planner::compile("manifest", &manifest, &deployment_config()).unwrap();
    crate::deploy::planner::attach_native_services(
        &manifest,
        &mut deployments,
        &[fact_store_descriptor().unwrap()],
    )
    .unwrap();
    deployments.remove(0)
}

fn workloads<'a>(config: &'a K3sRuntimeConfig, kubectl: &'a FakeKubectl) -> Workloads<'a> {
    Workloads { config, kubectl }
}

/// Seeds the cluster with exactly what the renderer produces for one
/// deployment, so a converge pass sees no drift it did not put there.
fn seed_rendered(cluster: &mut FakeCluster, deployment: &DeploymentPlan) {
    let rendered = render(deployment, &kubernetes_config()).unwrap();
    for item in rendered["items"].as_array().unwrap() {
        let kind = item["kind"].as_str().unwrap().to_ascii_lowercase();
        let name = item["metadata"]["name"].as_str().unwrap().to_owned();
        let mut stored = item.clone();
        if kind == "deployment" {
            let replicas = stored["spec"]["replicas"].as_u64().unwrap_or(0);
            stored["metadata"]["generation"] = json!(1);
            stored["status"] = json!({
                "observedGeneration": 1,
                "replicas": replicas,
                "readyReplicas": replicas,
            });
        }
        cluster.objects.insert((kind, name), stored);
    }
}

fn seed_pods(
    cluster: &mut FakeCluster,
    deployment: &DeploymentPlan,
    runner_id: &str,
    ready: &[bool],
) {
    let rendered = render(deployment, &kubernetes_config()).unwrap();
    let name = runner_workload_name(deployment.deployment_id, runner_id);
    let workload = rendered["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["metadata"]["name"] == *name)
        .unwrap();
    let labels = workload["spec"]["template"]["metadata"]["labels"].clone();
    let containers = workload["spec"]["template"]["spec"]["containers"]
        .as_array()
        .unwrap()
        .len();
    for (ordinal, ready) in ready.iter().enumerate() {
        cluster.pods.push(pod(
            &labels,
            &format!("{name}-{ordinal:02}"),
            &format!("uid-{runner_id}-{ordinal}"),
            *ready,
            containers,
        ));
    }
}

fn target(runner_id: &str, desired_replicas: u32) -> RunnerTarget {
    RunnerTarget {
        runner_id: runner_id.into(),
        desired_replicas,
        plan_digest: None,
    }
}

// ---------------------------------------------------------------------
// Apply
// ---------------------------------------------------------------------

#[tokio::test]
async fn apply_sends_the_rendered_list_and_waits_for_every_runner() {
    let deployment = plan(MIXED_LANE_WORLD);
    let config = runtime_config();
    let kubectl = FakeKubectl::working();

    let outcomes = workloads(&config, &kubectl)
        .apply(&deployment)
        .await
        .unwrap();

    // One apply, carrying exactly what the renderer produced.
    let applies = kubectl.calls_with("apply");
    assert_eq!(applies.len(), 1);
    assert_eq!(
        applies[0].stdin.as_ref().unwrap(),
        &render(&deployment, &kubernetes_config()).unwrap()
    );
    assert_eq!(
        applies[0].arguments,
        vec![
            "apply",
            "--server-side",
            "--field-manager=valled",
            "--namespace",
            "valle",
            "-f",
            "-"
        ]
    );

    // Every runner's Deployment is waited on, by its revision-scoped name.
    let waited = kubectl
        .calls_with("rollout")
        .into_iter()
        .map(|call| call.arguments[2].clone())
        .collect::<Vec<_>>();
    let expected = deployment
        .runners
        .iter()
        .map(|runner| {
            format!(
                "deployment/{}",
                runner_workload_name(deployment.deployment_id, &runner.plan.tram_id)
            )
        })
        .collect::<Vec<_>>();
    assert_eq!(waited, expected);
    assert_eq!(waited.len(), 2);

    // Both lanes came through the one actuator, and a healthy Deployment
    // produces a healthy outcome carrying its pods.
    assert_eq!(outcomes.len(), deployment.runners.len());
    for outcome in &outcomes {
        assert_eq!(outcome.health, RunnerHealth::Healthy, "{outcome:?}");
        assert!(!outcome.instances.is_empty());
    }
    let runners = outcomes
        .iter()
        .map(|outcome| outcome.runner_id.as_str())
        .collect::<HashSet<_>>();
    assert_eq!(runners, HashSet::from(["worker", "fact-store"]));
}

#[tokio::test]
async fn a_failed_rollout_removes_only_the_candidates_own_resources() {
    let candidate = plan(MIXED_LANE_WORLD);
    let active = plan(MIXED_LANE_WORLD);
    let config = runtime_config();
    let kubectl = FakeKubectl::new(FakeCluster {
        settles_applies: true,
        rollout_failure: Some("timed out waiting for the condition".into()),
        ..Default::default()
    });
    // Another revision of the same world is already serving.
    seed_rendered(&mut kubectl.cluster.lock().unwrap(), &active);

    let outcomes = workloads(&config, &kubectl)
        .apply(&candidate)
        .await
        .unwrap();

    assert_eq!(outcomes.len(), candidate.runners.len());
    assert!(outcomes.iter().all(|outcome| {
        matches!(outcome.health, RunnerHealth::Failed { .. }) && outcome.instances.is_empty()
    }));

    let deletes = kubectl.calls_with("delete");
    assert_eq!(deletes.len(), 1);
    assert_eq!(
        deletes[0].arguments[deletes[0]
            .arguments
            .iter()
            .position(|argument| argument == "--selector")
            .unwrap()
            + 1],
        format!(
            "app.kubernetes.io/managed-by=valled,valle.dev/deployment-id={}",
            candidate.deployment_id
        )
    );

    // The other revision is untouched.
    let cluster = kubectl.cluster.lock().unwrap();
    for runner in &active.runners {
        let name = runner_workload_name(active.deployment_id, &runner.plan.tram_id);
        assert!(cluster.objects.contains_key(&("deployment".into(), name)));
    }
}

// ---------------------------------------------------------------------
// Converge
// ---------------------------------------------------------------------

#[tokio::test]
async fn a_partially_ready_deployment_is_starting() {
    let deployment = plan(SYSTEM_WORLD);
    let config = runtime_config();
    let kubectl = FakeKubectl::working();
    {
        let mut cluster = kubectl.cluster.lock().unwrap();
        seed_rendered(&mut cluster, &deployment);
        let name = runner_workload_name(deployment.deployment_id, "worker");
        let stored = cluster
            .objects
            .get_mut(&("deployment".into(), name))
            .unwrap();
        stored["spec"]["replicas"] = json!(2);
        stored["status"] = json!({"observedGeneration": 1, "replicas": 2, "readyReplicas": 1});
        seed_pods(&mut cluster, &deployment, "worker", &[true, false]);
    }

    let observations = workloads(&config, &kubectl)
        .converge(&deployment, &[target("worker", 2)])
        .await
        .unwrap();

    assert_eq!(observations[0].status, RunnerObservationStatus::Starting);
    assert_eq!(observations[0].ready_replicas, 1);
    assert_eq!(observations[0].desired_replicas, 2);
    // Both pods are recorded: one that is not ready is still running.
    assert_eq!(observations[0].instances.len(), 2);
    // A pod is never deleted or restarted as routine repair.
    assert!(kubectl.calls_with("delete").is_empty());
}

#[tokio::test]
async fn a_replica_failure_is_terminal() {
    let deployment = plan(SYSTEM_WORLD);
    let config = runtime_config();
    let kubectl = FakeKubectl::working();
    {
        let mut cluster = kubectl.cluster.lock().unwrap();
        seed_rendered(&mut cluster, &deployment);
        let name = runner_workload_name(deployment.deployment_id, "worker");
        cluster
            .objects
            .get_mut(&("deployment".into(), name))
            .unwrap()["status"]["conditions"] = json!([{
            "type": "ReplicaFailure",
            "status": "True",
            "message": "pods \"worker\" is forbidden: exceeded quota"
        }]);
    }

    let observations = workloads(&config, &kubectl)
        .converge(&deployment, &[target("worker", 1)])
        .await
        .unwrap();

    let RunnerObservationStatus::Failed { reason } = &observations[0].status else {
        panic!("expected a failed observation, got {:?}", observations[0]);
    };
    assert!(reason.contains("ReplicaFailure"), "{reason}");
    assert!(reason.contains("exceeded quota"), "{reason}");
}

#[tokio::test]
async fn a_progress_deadline_is_terminal() {
    let deployment = plan(SYSTEM_WORLD);
    let config = runtime_config();
    let kubectl = FakeKubectl::working();
    {
        let mut cluster = kubectl.cluster.lock().unwrap();
        seed_rendered(&mut cluster, &deployment);
        let name = runner_workload_name(deployment.deployment_id, "worker");
        cluster
            .objects
            .get_mut(&("deployment".into(), name))
            .unwrap()["status"]["conditions"] = json!([{
            "type": "Progressing",
            "status": "False",
            "reason": "ProgressDeadlineExceeded",
            "message": "ReplicaSet has timed out progressing"
        }]);
    }

    let observations = workloads(&config, &kubectl)
        .converge(&deployment, &[target("worker", 1)])
        .await
        .unwrap();

    let RunnerObservationStatus::Failed { reason } = &observations[0].status else {
        panic!("expected a failed observation, got {:?}", observations[0]);
    };
    assert!(reason.contains("progress deadline"), "{reason}");
}

#[tokio::test]
async fn converge_scales_through_the_authoritative_deployment_specification() {
    let deployment = plan(SYSTEM_WORLD);
    let config = runtime_config();
    let kubectl = FakeKubectl::working();
    {
        let mut cluster = kubectl.cluster.lock().unwrap();
        seed_rendered(&mut cluster, &deployment);
        seed_pods(&mut cluster, &deployment, "worker", &[true]);
    }

    let observations = workloads(&config, &kubectl)
        .converge(&deployment, &[target("worker", 3)])
        .await
        .unwrap();

    // The authoritative reapply carries the live replica target and every
    // other Valled-owned field. It never performs a per-pod action.
    let applies = kubectl.calls_with("apply");
    assert_eq!(applies.len(), 1);
    let name = runner_workload_name(deployment.deployment_id, "worker");
    let applied = applies[0].stdin.as_ref().unwrap();
    assert_eq!(applied["items"][0]["metadata"]["name"], *name);
    assert_eq!(applied["items"][0]["spec"]["replicas"], 3);
    assert!(kubectl.calls_with("patch").is_empty());
    assert!(kubectl.calls_with("delete").is_empty());
    assert_eq!(observations[0].desired_replicas, 3);

    // And the live target, not the plan's baseline, is what stuck.
    let cluster = kubectl.cluster.lock().unwrap();
    assert_eq!(
        cluster.objects[&("deployment".into(), name)]["spec"]["replicas"],
        3
    );
}

#[tokio::test]
async fn converge_reapplies_a_deployment_whose_owned_specification_drifted() {
    let deployment = plan(SYSTEM_WORLD);
    let config = runtime_config();
    let kubectl = FakeKubectl::working();
    let name = runner_workload_name(deployment.deployment_id, "worker");
    {
        let mut cluster = kubectl.cluster.lock().unwrap();
        seed_rendered(&mut cluster, &deployment);
        cluster
            .objects
            .get_mut(&("deployment".into(), name.clone()))
            .unwrap()["spec"]["template"]["spec"]["containers"][0]["image"] =
            json!("registry.invalid/untrusted:latest");
    }

    let observations = workloads(&config, &kubectl)
        .converge(&deployment, &[target("worker", 2)])
        .await
        .unwrap();

    // Reapplying the expected controller specification is the repair.
    let applies = kubectl.calls_with("apply");
    assert_eq!(applies.len(), 1);
    let applied = applies[0].stdin.as_ref().unwrap();
    let items = applied["items"].as_array().unwrap();
    assert_eq!(items.len(), 1, "only the drifted runner is reapplied");
    assert_eq!(items[0]["metadata"]["name"], *name);
    assert_eq!(
        items[0]["spec"]["template"]["spec"]["containers"][0]["image"],
        deployment.container.image
    );
    // The reapply carries the live target, not the plan's baseline.
    assert_eq!(items[0]["spec"]["replicas"], 2);
    assert!(kubectl.calls_with("patch").is_empty());
    assert_eq!(observations[0].status, RunnerObservationStatus::Healthy);
}

#[tokio::test]
async fn converge_restores_a_missing_native_service_config_map() {
    let deployment = plan(MIXED_LANE_WORLD);
    let config = runtime_config();
    let kubectl = FakeKubectl::working();
    let config_name = runner_config_map_name(deployment.deployment_id, "fact-store");
    {
        let mut cluster = kubectl.cluster.lock().unwrap();
        seed_rendered(&mut cluster, &deployment);
        seed_pods(&mut cluster, &deployment, "fact-store", &[true]);
        cluster
            .objects
            .remove(&("configmap".into(), config_name.clone()));
    }

    let observations = workloads(&config, &kubectl)
        .converge(&deployment, &[target("fact-store", 1)])
        .await
        .unwrap();

    assert_eq!(observations[0].status, RunnerObservationStatus::Healthy);
    let applies = kubectl.calls_with("apply");
    assert_eq!(applies.len(), 1);
    assert_eq!(
        applies[0].stdin.as_ref().unwrap()["items"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert!(
        kubectl
            .cluster
            .lock()
            .unwrap()
            .objects
            .contains_key(&("configmap".into(), config_name))
    );
}

#[tokio::test]
async fn converge_refuses_a_runner_pinned_to_another_plan() {
    let deployment = plan(SYSTEM_WORLD);
    let config = runtime_config();
    let kubectl = FakeKubectl::working();
    seed_rendered(&mut kubectl.cluster.lock().unwrap(), &deployment);

    let observations = workloads(&config, &kubectl)
        .converge(
            &deployment,
            &[RunnerTarget {
                runner_id: "worker".into(),
                desired_replicas: 1,
                plan_digest: Some("f".repeat(64)),
            }],
        )
        .await
        .unwrap();

    assert!(matches!(
        observations[0].status,
        RunnerObservationStatus::Failed { .. }
    ));
    // A state mismatch is reported, never silently repaired over.
    assert!(kubectl.calls_with("apply").is_empty());
    assert!(kubectl.calls_with("patch").is_empty());
}

#[tokio::test]
async fn a_service_pod_is_ready_only_when_every_container_is() {
    let deployment = plan(MIXED_LANE_WORLD);
    let config = runtime_config();
    let kubectl = FakeKubectl::working();
    {
        let mut cluster = kubectl.cluster.lock().unwrap();
        seed_rendered(&mut cluster, &deployment);
        // The pod reports itself Ready, but its Sact container is not.
        let name = runner_workload_name(deployment.deployment_id, "fact-store");
        let rendered = render(&deployment, &kubernetes_config()).unwrap();
        let workload = rendered["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["metadata"]["name"] == *name)
            .unwrap()
            .clone();
        let labels = workload["spec"]["template"]["metadata"]["labels"].clone();
        let mut half_ready = pod(&labels, &format!("{name}-00"), "uid-fact-store-0", true, 2);
        half_ready["status"]["containerStatuses"][1]["ready"] = json!(false);
        cluster.pods.push(half_ready);
    }

    let observations = workloads(&config, &kubectl)
        .converge(&deployment, &[target("fact-store", 1)])
        .await
        .unwrap();

    assert_eq!(observations[0].ready_replicas, 0);
    assert_eq!(observations[0].status, RunnerObservationStatus::Starting);
}

// ---------------------------------------------------------------------
// Cleanup and orphan sweeping
// ---------------------------------------------------------------------

#[tokio::test]
async fn cleanup_removes_only_the_named_deployment_revision() {
    let doomed = plan(MIXED_LANE_WORLD);
    let survivor = plan(MIXED_LANE_WORLD);
    let config = runtime_config();
    let kubectl = FakeKubectl::working();
    {
        let mut cluster = kubectl.cluster.lock().unwrap();
        seed_rendered(&mut cluster, &doomed);
        seed_rendered(&mut cluster, &survivor);
    }

    let removed = workloads(&config, &kubectl)
        .remove_deployment_resources(doomed.deployment_id)
        .await
        .unwrap();

    assert!(!removed.is_empty());
    let cluster = kubectl.cluster.lock().unwrap();
    for runner in &doomed.runners {
        let name = runner_workload_name(doomed.deployment_id, &runner.plan.tram_id);
        assert!(!cluster.objects.contains_key(&("deployment".into(), name)));
    }
    assert!(!cluster.objects.contains_key(&(
        "configmap".into(),
        runner_config_map_name(doomed.deployment_id, "fact-store")
    )));
    // The other revision of the same world is untouched.
    for runner in &survivor.runners {
        let name = runner_workload_name(survivor.deployment_id, &runner.plan.tram_id);
        assert!(cluster.objects.contains_key(&("deployment".into(), name)));
    }
}

#[tokio::test]
async fn cleanup_of_an_already_absent_revision_succeeds() {
    let config = runtime_config();
    let kubectl = FakeKubectl::working();

    let removed = workloads(&config, &kubectl)
        .remove_deployment_resources(Uuid::now_v7())
        .await
        .unwrap();

    assert!(removed.is_empty());
}

#[tokio::test]
async fn orphan_sweeping_spares_every_active_deployment_id() {
    let active = plan(MIXED_LANE_WORLD);
    let draining = plan(MIXED_LANE_WORLD);
    let orphan = plan(MIXED_LANE_WORLD);
    let config = runtime_config();
    let kubectl = FakeKubectl::working();
    {
        let mut cluster = kubectl.cluster.lock().unwrap();
        for deployment in [&active, &draining, &orphan] {
            seed_rendered(&mut cluster, deployment);
        }
    }

    // An active revision and the draining previous revision of the same
    // world coexist; only the deployment id decides what may be swept.
    let still_running = HashSet::from([active.deployment_id, draining.deployment_id]);
    let removed = workloads(&config, &kubectl)
        .sweep_orphans(&still_running)
        .await
        .unwrap();

    assert!(!removed.is_empty());
    let cluster = kubectl.cluster.lock().unwrap();
    for deployment in [&active, &draining] {
        for runner in &deployment.runners {
            let name = runner_workload_name(deployment.deployment_id, &runner.plan.tram_id);
            assert!(
                cluster.objects.contains_key(&("deployment".into(), name)),
                "sweeping removed a deployment id that is still active"
            );
        }
    }
    for runner in &orphan.runners {
        let name = runner_workload_name(orphan.deployment_id, &runner.plan.tram_id);
        assert!(!cluster.objects.contains_key(&("deployment".into(), name)));
    }
    // Pods and ReplicaSets are never deleted directly; their Deployment
    // owner takes them.
    for call in kubectl.calls_with("delete") {
        assert_eq!(call.arguments[1], "deployment,configmap");
    }
}

// ---------------------------------------------------------------------
// Workflow router
// ---------------------------------------------------------------------

fn routed_plan(deployment: &DeploymentPlan) -> valle_core::workflow::WorkflowPlan {
    valle_core::workflow::WorkflowPlan {
        schema_version: 1,
        deployment_id: deployment.deployment_id.to_string(),
        world_id: deployment.world_id.clone(),
        max_hops: 16,
        routes: vec![valle_core::workflow::WorkflowRoute {
            id: "raw-to-store".into(),
            from_binding_id: "worker".into(),
            from_tram_id: "worker".into(),
            contract: ContractId::declared("facts").unwrap(),
            to_binding_id: "fact-store".into(),
            to_tram_id: "fact-store".into(),
            to_subject: "unused.subject".into(),
            descriptor_ref: None,
            native_service: None,
            transform_id: None,
        }],
        page_index: vec![],
    }
}

fn router_config() -> K3sRuntimeConfig {
    K3sRuntimeConfig {
        router: Some(super::RouterRuntimeConfig {
            image: format!("localhost:5000/valle/control@sha256:{}", "a".repeat(64)),
            database_secret: "valle-vroster-db".into(),
            database_secret_key: "DATABASE_URL".into(),
            allow_insecure_development: true,
        }),
        ..runtime_config()
    }
}

#[tokio::test]
async fn a_routed_candidate_gets_a_router_pinned_to_its_own_plan() {
    let deployment = plan(MIXED_LANE_WORLD);
    let workflow = routed_plan(&deployment);
    let config = router_config();
    let kubectl = FakeKubectl::working();

    workloads(&config, &kubectl)
        .start_router(&deployment, &workflow)
        .await
        .unwrap();

    let name = super::router_name(deployment.deployment_id);
    let rollouts = kubectl.calls_with("rollout");
    assert!(rollouts.iter().any(|call| call.arguments.iter().any(|a| a.ends_with(&name))));
    let cluster = kubectl.cluster.lock().unwrap();
    let config_map = cluster
        .objects
        .get(&("configmap".into(), name.clone()))
        .expect("router ConfigMap applied");
    let pinned: valle_core::workflow::WorkflowPlan = serde_json::from_str(
        config_map["data"]["workflow-plan.json"].as_str().unwrap(),
    )
    .unwrap();
    assert_eq!(pinned, workflow);
    let roster: Value =
        serde_json::from_str(config_map["data"]["vroster.json"].as_str().unwrap()).unwrap();
    assert_eq!(roster["deployment_id"], deployment.deployment_id.to_string());

    // Owned by this revision, so abort/undeploy/sweep remove it; no runner
    // label, so runner observation never counts its pod.
    let workload = cluster
        .objects
        .get(&("deployment".into(), name))
        .expect("router Deployment applied");
    let labels = &workload["metadata"]["labels"];
    assert_eq!(labels["app.kubernetes.io/managed-by"], "valled");
    assert_eq!(labels["valle.dev/deployment-id"], deployment.deployment_id.to_string());
    assert!(labels.get("valle.dev/runner-id").is_none());
    assert_eq!(
        super::observe::owned_deployment_id(workload),
        Some(deployment.deployment_id)
    );
    let container = &workload["spec"]["template"]["spec"]["containers"][0];
    assert_eq!(
        container["command"],
        json!(["vroster", "--config", "/etc/valle/vroster.json", "serve-workflow",
               "--plan", "/etc/valle/workflow-plan.json"])
    );
    assert_eq!(
        workload["spec"]["template"]["spec"]["initContainers"][0]["command"][3],
        "migrate"
    );
}

#[tokio::test]
async fn a_routed_candidate_without_a_router_image_is_refused() {
    let deployment = plan(MIXED_LANE_WORLD);
    let config = runtime_config();
    let kubectl = FakeKubectl::working();

    let error = workloads(&config, &kubectl)
        .start_router(&deployment, &routed_plan(&deployment))
        .await
        .unwrap_err();

    assert!(error.to_string().contains("VALLE_ROUTER_IMAGE"));
    assert!(kubectl.calls_with("apply").is_empty());
}

#[tokio::test]
async fn a_router_that_does_not_roll_out_fails_the_candidate() {
    let deployment = plan(MIXED_LANE_WORLD);
    let config = router_config();
    let kubectl = FakeKubectl::new(FakeCluster {
        settles_applies: true,
        rollout_failure: Some("ImagePullBackOff".into()),
        ..Default::default()
    });

    let error = workloads(&config, &kubectl)
        .start_router(&deployment, &routed_plan(&deployment))
        .await
        .unwrap_err();

    assert!(error.to_string().contains("ImagePullBackOff"));
}

#[tokio::test]
async fn a_router_refuses_another_deployments_plan() {
    let deployment = plan(MIXED_LANE_WORLD);
    let other = plan(MIXED_LANE_WORLD);
    let config = router_config();
    let kubectl = FakeKubectl::working();

    let error = workloads(&config, &kubectl)
        .start_router(&deployment, &routed_plan(&other))
        .await
        .unwrap_err();

    assert!(error.to_string().contains("workflow plan belongs to deployment"));
    assert!(kubectl.calls_with("apply").is_empty());
}
