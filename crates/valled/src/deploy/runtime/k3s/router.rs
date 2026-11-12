//! The per-deployment workflow router (Vroster).
//!
//! A routed deployment is only usable once something consumes its runners'
//! results and dispatches the next hop. Valled starts one Vroster per routed
//! deployment revision, pinned to the exact `WorkflowPlan` the scheduler will
//! stamp into every job. The resources carry the same managed-by and
//! deployment-id labels as the runners, so abort, undeploy, and the orphan
//! sweep remove the router together with its revision. They carry no runner
//! label, so runner observation and convergence never count or touch them.

use serde_json::{Value, json};
use uuid::Uuid;
use valle_core::workflow::WorkflowPlan;

use crate::{
    deploy::kubernetes::{LABEL_DEPLOYMENT_ID, LABEL_MANAGED_BY, LABEL_WORLD_ID, MANAGED_BY},
    proto::deploy::DeploymentPlan,
};

pub const LABEL_COMPONENT: &str = "valle.dev/component";
pub const ROUTER_COMPONENT: &str = "workflow-router";
const CONFIG_DIR: &str = "/etc/valle";

/// How Valled launches a router. The image is the control image that ships
/// the `vroster` binary; the secret holds Vroster's own `DATABASE_URL`, which
/// must not be Valled's database.
#[derive(Debug, Clone)]
pub struct RouterRuntimeConfig {
    pub image: String,
    pub database_secret: String,
    pub database_secret_key: String,
    /// Passes `VROSTER_ALLOW_INSECURE_DEVELOPMENT` for unauthenticated dev NATS.
    pub allow_insecure_development: bool,
}

/// Router resource name. Runner workloads always start with `valle-`, so the
/// `vroster-` prefix cannot collide with any runner id. 40 characters.
pub fn router_name(deployment_id: Uuid) -> String {
    format!("vroster-{}", deployment_id.simple())
}

pub fn render_router(
    deployment: &DeploymentPlan,
    plan: &WorkflowPlan,
    router: &RouterRuntimeConfig,
    namespace: &str,
    nats_url: &str,
) -> anyhow::Result<Value> {
    anyhow::ensure!(
        plan.deployment_id == deployment.deployment_id.to_string()
            && plan.world_id == deployment.world_id,
        "workflow plan belongs to deployment {} of `{}`, not {} of `{}`",
        plan.deployment_id,
        plan.world_id,
        deployment.deployment_id,
        deployment.world_id
    );
    anyhow::ensure!(!plan.routes.is_empty(), "a router needs at least one route");
    anyhow::ensure!(
        router.image.contains("@sha256:"),
        "router image must be pinned by digest"
    );
    let name = router_name(deployment.deployment_id);
    let deployment_id = deployment.deployment_id.to_string();
    let labels = json!({
        LABEL_MANAGED_BY: MANAGED_BY,
        LABEL_DEPLOYMENT_ID: deployment_id,
        LABEL_WORLD_ID: crate::deploy::names::resource_name(&deployment.world_id),
        LABEL_COMPONENT: ROUTER_COMPONENT,
    });
    // Vroster's config requires one target route even when it only serves a
    // workflow; this subject is never polled by `serve-workflow`.
    let namespace_token = format!("w{}", deployment.deployment_id.simple());
    let roster = json!({
        "schema_version": 1,
        "deployment_id": deployment_id,
        "namespace": namespace_token,
        "batch_size": 10,
        "poll_interval_seconds": 15,
        "routes": {"unused-target-inventory": {
            "subject": format!("valle.vroster.{namespace_token}.targets")}},
    });
    let config_map = json!({
        "apiVersion": "v1",
        "kind": "ConfigMap",
        "metadata": {"name": name, "namespace": namespace, "labels": labels},
        "immutable": true,
        "data": {
            "workflow-plan.json": serde_json::to_string(plan)?,
            "vroster.json": serde_json::to_string(&roster)?,
        },
    });

    let config = format!("{CONFIG_DIR}/vroster.json");
    let plan_path = format!("{CONFIG_DIR}/workflow-plan.json");
    let base = ["vroster", "--config", config.as_str()];
    let command = |extra: &[&str]| -> Value {
        json!(base.iter().chain(extra).copied().collect::<Vec<_>>())
    };
    let health = command(&["health", "--plan", &plan_path]);
    let probe = |period: u32, failures: u32| -> Value {
        json!({"exec": {"command": health}, "periodSeconds": period,
               "timeoutSeconds": 15, "failureThreshold": failures})
    };
    let mut env = vec![
        json!({"name": "NATS_URL", "value": nats_url}),
        json!({"name": "RUST_LOG", "value": "vroster=info"}),
        json!({"name": "DATABASE_URL", "valueFrom": {"secretKeyRef": {
            "name": router.database_secret, "key": router.database_secret_key}}}),
    ];
    if router.allow_insecure_development {
        env.push(json!({"name": "VROSTER_ALLOW_INSECURE_DEVELOPMENT", "value": "true"}));
    }
    let security = json!({
        "allowPrivilegeEscalation": false,
        "readOnlyRootFilesystem": true,
        "capabilities": {"drop": ["ALL"]},
    });
    let mounts = json!([
        {"name": "config", "mountPath": CONFIG_DIR, "readOnly": true},
        {"name": "tmp", "mountPath": "/tmp"},
    ]);
    let resources = json!({"requests": {"cpu": "50m", "memory": "64Mi"}, "limits": {"memory": "512Mi"}});
    let workload = json!({
        "apiVersion": "apps/v1",
        "kind": "Deployment",
        "metadata": {"name": name, "namespace": namespace, "labels": labels},
        "spec": {
            "replicas": 1,
            // One consumer set per deployment: never run two routers at once.
            "strategy": {"type": "Recreate"},
            "selector": {"matchLabels": {
                LABEL_DEPLOYMENT_ID: deployment_id, LABEL_COMPONENT: ROUTER_COMPONENT}},
            "template": {
                "metadata": {"labels": labels},
                "spec": {
                    "automountServiceAccountToken": false,
                    "terminationGracePeriodSeconds": 30,
                    "securityContext": {
                        "runAsNonRoot": true, "runAsUser": 10001, "runAsGroup": 10001,
                        "fsGroup": 10001, "seccompProfile": {"type": "RuntimeDefault"}},
                    "initContainers": [{
                        "name": "migrate", "image": router.image,
                        "imagePullPolicy": "IfNotPresent",
                        "command": command(&["migrate"]),
                        "env": env, "securityContext": security,
                        "resources": resources, "volumeMounts": mounts,
                    }],
                    "containers": [{
                        "name": "vroster", "image": router.image,
                        "imagePullPolicy": "IfNotPresent",
                        "command": command(&["serve-workflow", "--plan", &plan_path]),
                        "env": env, "securityContext": security,
                        "resources": resources, "volumeMounts": mounts,
                        "startupProbe": probe(5, 48),
                        "readinessProbe": probe(10, 3),
                    }],
                    "volumes": [
                        {"name": "config", "configMap": {"name": name}},
                        {"name": "tmp", "emptyDir": {}},
                    ],
                },
            },
        },
    });
    Ok(json!({"apiVersion": "v1", "kind": "List", "items": [config_map, workload]}))
}
