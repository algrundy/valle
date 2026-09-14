//! Turning what Kubernetes reports into what the control plane records.
//!
//! Deliberately pure: every function here takes already-fetched JSON, so the
//! whole status mapping is unit-testable without a cluster.

use serde_json::Value;
use uuid::Uuid;

use crate::deploy::{
    kubernetes::{
        ANNOTATION_PLAN_DIGEST, LABEL_DEPLOYMENT_ID, LABEL_MANAGED_BY, LABEL_RUNNER_ID,
        LABEL_WORLD_ID, MANAGED_BY,
    },
    runtime::{RunnerInstance, RunnerObservationStatus},
};

/// What a runner's Deployment must still say about itself for Valled to
/// accept that it is the object Valled rendered.
pub(crate) struct WorkloadIdentity {
    pub deployment_id: Uuid,
    pub world_id: String,
    pub runner_id: String,
    pub plan_digest: String,
}

/// The pods a runner's Deployment currently owns.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct PodInventory {
    /// Sorted by pod name so the recorded snapshot is stable between passes.
    pub instances: Vec<RunnerInstance>,
    /// Pods whose every container Kubernetes reports ready.
    pub ready: u32,
}

/// Collects one runner's pods from a `kubectl get pods` list.
///
/// Ownership comes from labels, never from the pod name: a Deployment-managed
/// pod's name is generated, and parsing it would let an unrelated pod that
/// happened to be named similarly be recorded as this runner's instance.
pub(crate) fn pod_inventory(list: &Value, deployment_id: Uuid, runner_id: &str) -> PodInventory {
    let deployment_id = deployment_id.to_string();
    let mut owned = list
        .get("items")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default()
        .iter()
        .filter(|pod| {
            label(pod, LABEL_DEPLOYMENT_ID) == Some(deployment_id.as_str())
                && label(pod, LABEL_RUNNER_ID) == Some(runner_id)
        })
        .filter_map(|pod| {
            let name = pod.pointer("/metadata/name").and_then(Value::as_str)?;
            // The pod UID, not its name, is the identity Kubernetes itself
            // treats as unique — a replacement pod can reuse neither.
            let uid = pod.pointer("/metadata/uid").and_then(Value::as_str)?;
            Some((name.to_owned(), uid.to_owned(), pod_is_ready(pod)))
        })
        .collect::<Vec<_>>();
    owned.sort_by(|left, right| left.0.cmp(&right.0));

    let ready = owned.iter().filter(|(_, _, ready)| *ready).count() as u32;
    PodInventory {
        instances: owned
            .into_iter()
            .enumerate()
            .map(|(index, (name, uid, _))| RunnerInstance {
                replica: index as u32,
                instance_id: uid,
                instance_name: name,
            })
            .collect(),
        ready,
    }
}

/// A pod counts as ready only when Kubernetes says the pod is ready *and*
/// reports every one of its containers ready. A service pod runs Vworker
/// beside its native service, so inspecting only the first container would
/// call a pod with a dead service ready.
fn pod_is_ready(pod: &Value) -> bool {
    let pod_ready = condition(pod, "Ready").is_some_and(|status| status == "True");
    let containers = pod
        .pointer("/status/containerStatuses")
        .and_then(Value::as_array);
    match containers {
        Some(containers) if !containers.is_empty() => {
            pod_ready
                && containers
                    .iter()
                    .all(|container| container.get("ready").and_then(Value::as_bool) == Some(true))
        }
        // No container statuses yet means the pod has not started its
        // containers; it is not ready regardless of what the summary says.
        _ => false,
    }
}

/// Maps one Deployment's reported state onto a runner status.
///
/// Returns the ready count alongside the status so callers record the same
/// number the verdict was reached with.
pub(crate) fn observe_deployment(
    document: Option<&Value>,
    pods: &PodInventory,
    identity: &WorkloadIdentity,
    desired_replicas: u32,
    workload_name: &str,
) -> (u32, RunnerObservationStatus) {
    let Some(document) = document else {
        return (
            0,
            RunnerObservationStatus::failed(format!("Deployment `{workload_name}` does not exist")),
        );
    };

    // Nothing about an object Valled cannot recognize is trustworthy, so
    // none of its apparent capacity is reported either.
    if let Err(reason) = verify_ownership(document, identity) {
        return (0, RunnerObservationStatus::failed(reason));
    }

    // A terminal controller failure does not stop whatever is already
    // serving, so the pods that are genuinely ready are still reported.
    if let Some(reason) = terminal_failure(document) {
        return (pods.ready, RunnerObservationStatus::failed(reason));
    }

    // The reported replica counts belong to the last specification the
    // controller actually saw; until it catches up they describe the old
    // one.
    let generation = document
        .pointer("/metadata/generation")
        .and_then(Value::as_i64);
    let observed = document
        .pointer("/status/observedGeneration")
        .and_then(Value::as_i64);
    if generation.is_none() || observed != generation {
        return (0, RunnerObservationStatus::Starting);
    }

    // Kubernetes' own `readyReplicas` already accounts for every container,
    // but the stricter per-pod check above governs: taking the lower of the
    // two never reports more capacity than is actually serving.
    let reported = document
        .pointer("/status/readyReplicas")
        .and_then(Value::as_u64)
        .unwrap_or(0) as u32;
    let ready = reported.min(pods.ready);

    if ready == desired_replicas {
        // Scaled to zero with nothing running is exactly the desired state.
        (ready, RunnerObservationStatus::Healthy)
    } else {
        (ready, RunnerObservationStatus::Starting)
    }
}

/// Reads the deployment id an object was rendered for, used by orphan
/// sweeping to decide whether its deployment is still active.
pub(crate) fn owned_deployment_id(document: &Value) -> Option<Uuid> {
    if label(document, LABEL_MANAGED_BY) != Some(MANAGED_BY) {
        return None;
    }
    Uuid::parse_str(label(document, LABEL_DEPLOYMENT_ID)?).ok()
}

fn verify_ownership(document: &Value, identity: &WorkloadIdentity) -> Result<(), String> {
    let deployment_id = identity.deployment_id.to_string();
    let expected = [
        (LABEL_MANAGED_BY, MANAGED_BY),
        (LABEL_DEPLOYMENT_ID, deployment_id.as_str()),
        (LABEL_WORLD_ID, identity.world_id.as_str()),
        (LABEL_RUNNER_ID, identity.runner_id.as_str()),
    ];
    for (name, wanted) in expected {
        let actual = label(document, name);
        if actual != Some(wanted) {
            return Err(format!(
                "Deployment ownership mismatch for label `{name}`: expected `{wanted}`, found `{}`",
                actual.unwrap_or("<missing>")
            ));
        }
    }
    let digest = document
        .pointer("/metadata/annotations")
        .and_then(|annotations| annotations.get(ANNOTATION_PLAN_DIGEST))
        .and_then(Value::as_str);
    if digest != Some(identity.plan_digest.as_str()) {
        return Err(format!(
            "Deployment is pinned to plan digest `{}` rather than `{}`",
            digest.unwrap_or("<missing>"),
            identity.plan_digest
        ));
    }
    Ok(())
}

fn terminal_failure(document: &Value) -> Option<String> {
    if condition(document, "ReplicaFailure").is_some_and(|status| status == "True") {
        return Some(format!(
            "Deployment reports ReplicaFailure: {}",
            condition_message(document, "ReplicaFailure")
                .unwrap_or("no message was reported")
                .to_owned()
        ));
    }
    let progressing_stalled = conditions(document).iter().any(|condition| {
        condition.get("type").and_then(Value::as_str) == Some("Progressing")
            && condition.get("reason").and_then(Value::as_str) == Some("ProgressDeadlineExceeded")
    });
    if progressing_stalled {
        return Some(format!(
            "Deployment exceeded its progress deadline: {}",
            condition_message(document, "Progressing").unwrap_or("no message was reported")
        ));
    }
    None
}

fn conditions(document: &Value) -> &[Value] {
    document
        .pointer("/status/conditions")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default()
}

fn condition<'a>(document: &'a Value, kind: &str) -> Option<&'a str> {
    conditions(document)
        .iter()
        .find(|condition| condition.get("type").and_then(Value::as_str) == Some(kind))
        .and_then(|condition| condition.get("status"))
        .and_then(Value::as_str)
}

fn condition_message<'a>(document: &'a Value, kind: &str) -> Option<&'a str> {
    conditions(document)
        .iter()
        .find(|condition| condition.get("type").and_then(Value::as_str) == Some(kind))
        .and_then(|condition| condition.get("message"))
        .and_then(Value::as_str)
}

fn label<'a>(document: &'a Value, name: &str) -> Option<&'a str> {
    document
        .pointer("/metadata/labels")
        .and_then(|labels| labels.get(name))
        .and_then(Value::as_str)
}
