use serde_json::{Value, json};

use crate::deploy::names::{runner_config_map_name, runner_workload_name};
use crate::proto::deploy::DeploymentPlan;

/// Ownership labels stamped on every object Valled manages, on both the
/// object itself and the pod template it produces. The actuator selects,
/// verifies, and sweeps by these and never by a resource name.
pub const LABEL_MANAGED_BY: &str = "app.kubernetes.io/managed-by";
pub const LABEL_DEPLOYMENT_ID: &str = "valle.dev/deployment-id";
pub const LABEL_WORLD_ID: &str = "valle.dev/world-id";
pub const LABEL_RUNNER_ID: &str = "valle.dev/runner-id";
/// The native service a runner hosts (e.g. `sact.vhttp`), so cluster policy
/// can select a service's pods whatever their runner happens to be named.
pub const LABEL_SERVICE: &str = "valle.dev/service";

/// A component id as a Kubernetes label value: characters outside
/// `[A-Za-z0-9._-]` become `-`, at most 63, alphanumeric at both ends.
pub fn service_label_value(service_id: &str) -> String {
    let mapped: String = service_id
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') { c } else { '-' })
        .take(63)
        .collect();
    mapped.trim_matches(|c: char| !c.is_ascii_alphanumeric()).to_owned()
}
pub const MANAGED_BY: &str = "valled";

/// The runner's full immutable plan digest. An annotation rather than a
/// label: a blake3 hex digest is longer than a label value may be.
pub const ANNOTATION_PLAN_DIGEST: &str = "valle.dev/plan-digest";

/// How long Kubernetes waits for a terminating pod to stop on its own before
/// forcing it away. Ordinary scale-down is a replica-count change, so this is
/// the whole graceful-stop mechanism — there is no separate signal/wait/remove
/// sequence to run.
const TERMINATION_GRACE_PERIOD_SECONDS: u32 = 30;

/// The memory-backed volume the init container writes decrypted resources to
/// and the Sact service reads them from.
const SERVICE_RESOURCE_DIR: &str = "/run/valle/resources";
/// Where the private age identity is projected, for the init container alone.
const SERVICE_IDENTITY_DIR: &str = "/run/secrets/valle";
const SERVICE_IDENTITY_FILE: &str = "/run/secrets/valle/service-identity.age";

/// The uid/gid every container in a Valle pod runs as.
///
/// This is pinned at the **pod** level rather than left to each image's
/// `USER`, and that is load-bearing for the service lane: the init container
/// writes decrypted credentials into a shared volume as mode `0600`, and the
/// Sact container beside it is an independently built image whose own `USER`
/// Valled does not control. `runAsNonRoot` alone would let those two be
/// different non-root users, and a `0600` file is unreadable across that gap —
/// the service would start, pass its config check, and fail to resolve its
/// first connection. Pinning the id here makes "non-root" mean one specific
/// account. `fsGroup` additionally fixes the group ownership Kubernetes gives
/// the shared volume itself.
const RUN_AS_UID: u32 = 10001;
const RUN_AS_GID: u32 = 10001;

#[derive(Debug, Clone)]
pub struct KubernetesConfig {
    pub namespace: String,
    pub minio_secret: String,
    pub runtime_secret: String,
    pub minio_endpoint: String,
    pub minio_region: String,
    pub minio_allow_http: bool,
    pub minio_read_routes: String,
    pub minio_output_bucket: String,
    pub nats_url: String,
}

/// Renders one Kubernetes deployment per independently scalable system runner.
/// Writable, pod-private scratch space mounted into every native service.
pub const SERVICE_SCRATCH_DIR: &str = "/var/lib/valle/scratch";
const SERVICE_SCRATCH_LIMIT: &str = "256Mi";

pub fn render(deployment: &DeploymentPlan, config: &KubernetesConfig) -> anyhow::Result<Value> {
    let deployment_id = deployment.deployment_id.to_string();
    let mut items = Vec::new();
    for runner in &deployment.runners {
        // Revision-scoped: the active and the candidate revision of one
        // world share runner ids and may both exist, so the object name must
        // carry the deployment identity rather than the world's.
        let name = runner_workload_name(deployment.deployment_id, &runner.plan.tram_id);
        let mut labels = json!({
            "app.kubernetes.io/name": "vworker",
            "app.kubernetes.io/instance": name,
            LABEL_MANAGED_BY: MANAGED_BY,
            LABEL_DEPLOYMENT_ID: deployment_id,
            LABEL_WORLD_ID: deployment.world_id,
            LABEL_RUNNER_ID: runner.plan.tram_id,
        });
        // A Deployment's selector is immutable, so it keeps exactly the
        // identity labels; descriptive labels go on objects and pods only.
        let selector = labels.clone();
        if let Some(native) = runner.service.as_ref().and_then(|service| service.native.as_ref()) {
            labels[LABEL_SERVICE] = json!(service_label_value(native.descriptor.service_id.as_str()));
        }
        let mut environment = vec![
            env("VWORKER_PLAN_STORE", runner.object.store_id()),
            env("VWORKER_PLAN_BUCKET", runner.object.bucket()),
            env("VWORKER_PLAN_KEY", runner.object.object_key()),
            env("VWORKER_PLAN_BLAKE3", runner.object.digest().hex()),
            env("VWORKER_DEPLOYMENT_ID", &deployment_id),
            // Event-driven runtime status needs its own identity and
            // runtime kind; a worker must never infer these by parsing
            // its own pod name. Pod UID is used for instance identity
            // rather than name: it is the identity Kubernetes itself
            // treats as unique, unlike a Deployment-managed pod's name.
            env("VWORKER_RUNTIME_KIND", "kubernetes"),
            field_env("VWORKER_INSTANCE_ID", "metadata.uid"),
            field_env("VWORKER_INSTANCE_NAME", "metadata.name"),
            env("VWORKER_CACHE_ROOT", "/var/cache/valle"),
            env("VWORKER_HEALTH_FILE", "/var/run/valle/health"),
            env("VWORKER_MINIO_READ_ROUTES", &config.minio_read_routes),
            env("VWORKER_OUTPUT_BUCKET", &config.minio_output_bucket),
            env("MINIO_ENDPOINT", &config.minio_endpoint),
            env("MINIO_REGION", &config.minio_region),
            env("MINIO_ALLOW_HTTP", &config.minio_allow_http.to_string()),
            env("NATS_URL", &config.nats_url),
            secret_env("MINIO_ACCESS_KEY", &config.minio_secret, "access-key"),
            secret_env("MINIO_SECRET_KEY", &config.minio_secret, "secret-key"),
            secret_env(
                "VWORKER_DESCRIPTOR_KEYS_JSON",
                &config.runtime_secret,
                "descriptor-keys-json",
            ),
        ];
        let mut volume_mounts = vec![
            json!({"name": "cache", "mountPath": "/var/cache/valle"}),
            json!({"name": "runtime", "mountPath": "/var/run/valle"}),
        ];
        let mut volumes = vec![
            json!({"name": "cache", "emptyDir": {"sizeLimit": "512Mi"}}),
            json!({"name": "runtime", "emptyDir": {"sizeLimit": "1Mi"}}),
        ];
        let mut service_container = None;
        let mut service_config_map = None;
        let mut init_containers: Vec<Value> = Vec::new();
        if let Some(service) = &runner.service {
            service.validate_for(
                deployment.deployment_id,
                &deployment.world_id,
                &runner.plan.tram_id,
            )?;
            let binding = runner
                .plan
                .bindings
                .first()
                .ok_or_else(|| anyhow::anyhow!("service runner has no binding"))?;
            let native = service.native_for(binding)?;
            let descriptor = &native.descriptor;
            // ConfigMaps are immutable and deployment-scoped. A new revision
            // must never mutate the active revision's service configuration.
            let service_config_name =
                runner_config_map_name(deployment.deployment_id, &runner.plan.tram_id);
            let service_configuration = serde_json::to_string(&native.configuration)?;
            let service_configuration_digest = blake3::hash(service_configuration.as_bytes())
                .to_hex()
                .to_string();

            environment.push(env("VWORKER_RUNTIME_LANE", "service"));
            // The identity handshake expects the name the service gives
            // itself: the `service_id` its mounted configuration carries
            // (a declared runtime name, else the system id). Sealed
            // resources stay bound to the system id (init container).
            let runtime_service_id = native
                .configuration
                .get("service_id")
                .and_then(serde_json::Value::as_str)
                .unwrap_or(&service.service_id);
            environment.push(env("VWORKER_SERVICE_ID", runtime_service_id));
            environment.push(env(
                "VWORKER_NATIVE_SERVICE_URL",
                &format!("http://127.0.0.1:{}", descriptor.http.port),
            ));
            environment.push(env(
                "VWORKER_NATIVE_SERVICE_LIVENESS_PATH",
                &descriptor.http.liveness_path,
            ));
            environment.push(env(
                "VWORKER_NATIVE_SERVICE_READINESS_PATH",
                &descriptor.http.readiness_path,
            ));
            environment.push(env(
                "VWORKER_NATIVE_SERVICE_AUTH_TOKEN_FILE",
                "/run/valle/service-runtime/auth-token",
            ));

            volume_mounts.extend([
                json!({
                    "name": "service-config",
                    "mountPath": "/run/valle/config",
                    "readOnly": true
                }),
                json!({
                    "name": "service-resources",
                    "mountPath": SERVICE_RESOURCE_DIR,
                    "readOnly": true
                }),
                json!({
                    "name": "service-auth",
                    "mountPath": "/run/valle/service-runtime",
                    "readOnly": true
                }),
            ]);
            volumes.extend([
                json!({
                    "name": "service-config",
                    "configMap": {
                        "name": service_config_name,
                        "items": [{"key": "service.json", "path": "service.json"}]
                    }
                }),
                json!({
                    "name": "service-resources",
                    "emptyDir": {"medium": "Memory", "sizeLimit": "16Mi"}
                }),
                json!({
                    "name": "service-auth",
                    "secret": {
                        "secretName": config.runtime_secret,
                        "items": [{"key": "service-auth-token", "path": "auth-token"}]
                    }
                }),
                // The service's only writable path: private, disk-backed, and
                // gone with the pod (e.g. Vrf's capture work directories and
                // device locks). The root filesystem stays read-only.
                json!({
                    "name": "service-scratch",
                    "emptyDir": {"sizeLimit": SERVICE_SCRATCH_LIMIT}
                }),
            ]);

            service_config_map = Some(json!({
                "apiVersion": "v1",
                "kind": "ConfigMap",
                "metadata": {
                    "name": service_config_name,
                    "namespace": config.namespace,
                    "labels": labels,
                    "annotations": {
                        "valle.dev/service-config-digest": service_configuration_digest
                    }
                },
                "immutable": true,
                "data": {"service.json": service_configuration}
            }));
            service_container = Some(json!({
                "name": "service",
                "image": descriptor.image.pinned_reference(),
                "imagePullPolicy": "IfNotPresent",
                "command": [descriptor.startup.executable.clone()],
                "args": descriptor.startup.arguments.clone(),
                "ports": [{
                    "name": "service-http",
                    "containerPort": descriptor.http.port,
                    "protocol": "TCP"
                }],
                "env": [
                    {
                        "name": "SACT_AUTH_TOKEN_FILE",
                        "value": "/run/valle/service-runtime/auth-token"
                    },
                    {
                        "name": "VALLE_SERVICE_SCRATCH_DIR",
                        "value": SERVICE_SCRATCH_DIR
                    }
                ],
                "securityContext": {
                    "allowPrivilegeEscalation": false,
                    "readOnlyRootFilesystem": true,
                    "capabilities": {"drop": ["ALL"]}
                },
                "volumeMounts": [
                    {
                        "name": "service-config",
                        "mountPath": "/run/valle/config",
                        "readOnly": true
                    },
                    {
                        "name": "service-resources",
                        "mountPath": "/run/valle/resources",
                        "readOnly": true
                    },
                    {
                        "name": "service-auth",
                        "mountPath": "/run/valle/service-runtime",
                        "readOnly": true
                    },
                    {
                        "name": "service-scratch",
                        "mountPath": SERVICE_SCRATCH_DIR
                    }
                ],
                "resources": {
                    "requests": {"cpu": "100m", "memory": "128Mi"},
                    "limits": {"cpu": "1", "memory": "512Mi"}
                }
            }));
            if !service.sealed_resources.is_empty() {
                // The private identity and the ciphertext go to the init
                // container and nowhere else. The long-running Vworker
                // orchestrates the service; it has no reason to hold the key
                // that opens the service's credentials, and a container that
                // runs for weeks is a much worse place to keep one than a
                // container that exits in a second.
                init_containers.push(json!({
                    "name": "prepare-native-service",
                    "image": deployment.container.image,
                    "imagePullPolicy": "IfNotPresent",
                    "args": ["prepare-native-service"],
                    "env": [
                        env(
                            "VWORKER_SEALED_RESOURCES_JSON",
                            &serde_json::to_string(&service.sealed_resources)?,
                        ),
                        env("VWORKER_DEPLOYMENT_ID", &deployment_id),
                        env("VWORKER_WORLD_ID", &deployment.world_id),
                        env("VWORKER_RUNNER_ID", &runner.plan.tram_id),
                        env("VWORKER_SERVICE_ID", &service.service_id),
                        env(
                            "VWORKER_SERVICE_IDENTITY_FILE",
                            SERVICE_IDENTITY_FILE,
                        ),
                        env("VWORKER_SERVICE_RESOURCE_DIR", SERVICE_RESOURCE_DIR),
                    ],
                    "securityContext": {
                        "allowPrivilegeEscalation": false,
                        "readOnlyRootFilesystem": true,
                        "capabilities": {"drop": ["ALL"]}
                    },
                    "volumeMounts": [
                        {
                            "name": "service-resources",
                            "mountPath": SERVICE_RESOURCE_DIR
                        },
                        {
                            "name": "service-identity",
                            "mountPath": SERVICE_IDENTITY_DIR,
                            "readOnly": true
                        }
                    ],
                    "resources": {
                        "requests": {"cpu": "50m", "memory": "64Mi"},
                        "limits": {"cpu": "500m", "memory": "128Mi"}
                    }
                }));
                volumes.push(json!({
                    "name": "service-identity",
                    "secret": {
                        "secretName": config.runtime_secret,
                        "items": [{
                            "key": "service-identity",
                            "path": "service-identity.age"
                        }]
                    }
                }));
            }
        } else {
            if runner.plan.bindings.iter().any(|binding| {
                binding
                    .capabilities
                    .contains(&valle_core::components::HostCapability::ReadClickhouse)
            }) {
                environment.push(secret_env(
                    "VWORKER_CLICKHOUSE_URL",
                    &config.runtime_secret,
                    "clickhouse-url",
                ));
            }
            if runner.plan.bindings.iter().any(|binding| {
                binding
                    .capabilities
                    .contains(&valle_core::components::HostCapability::ReadPostgres)
            }) {
                environment.push(secret_env(
                    "VWORKER_POSTGRES_URL",
                    &config.runtime_secret,
                    "postgres-url",
                ));
            }
        }
        // Readiness and liveness ask different questions of the same pod, so
        // the service lane extends them with different gates. Readiness adds
        // the service's `/health/ready`, which goes false during a drain or a
        // backend outage and must not restart anything. Liveness adds its
        // `/health/live`, so a Sact process that has wedged while holding its
        // port is restarted instead of leaving the pod unready forever.
        let readiness_command = if service_container.is_some() {
            vec!["vworker", "health", "--native-service-readiness"]
        } else {
            vec!["vworker", "health"]
        };
        let startup_command = readiness_command.clone();
        let liveness_command = if service_container.is_some() {
            vec!["vworker", "health", "--native-service-liveness"]
        } else {
            vec!["vworker", "health"]
        };
        let mut containers = vec![json!({
            "name": "vworker",
            "image": deployment.container.image,
            "imagePullPolicy": "IfNotPresent",
            "args": deployment.container.args,
            "env": environment,
            "securityContext": {
                "allowPrivilegeEscalation": false,
                "readOnlyRootFilesystem": true,
                "capabilities": {"drop": ["ALL"]}
            },
            "volumeMounts": volume_mounts,
            "startupProbe": {
                "exec": {"command": startup_command},
                "failureThreshold": 30,
                "periodSeconds": 2
            },
            "readinessProbe": {
                "exec": {"command": readiness_command},
                "periodSeconds": 10
            },
            "livenessProbe": {
                "exec": {"command": liveness_command},
                "periodSeconds": 30,
                "failureThreshold": 3
            },
            "resources": {
                "requests": {"cpu": "100m", "memory": "128Mi"},
                "limits": {"cpu": "1", "memory": "512Mi"}
            }
        })];
        if let Some(container) = service_container {
            containers.push(container);
        }
        let resource = json!({
            "apiVersion": "apps/v1",
            "kind": "Deployment",
            "metadata": {
                "name": name,
                "namespace": config.namespace,
                "labels": labels,
                "annotations": {
                    "valle.dev/manifest-digest": deployment.manifest_digest,
                    ANNOTATION_PLAN_DIGEST: runner.object.digest().hex(),
                    "valle.dev/baseline-replicas": runner.replicas.baseline.to_string(),
                    "valle.dev/minimum-replicas": runner.replicas.minimum()?.to_string(),
                    "valle.dev/maximum-replicas": runner.replicas.maximum()?.to_string(),
                }
            },
            "spec": {
                // A future Kubernetes actuator patches this from PostgreSQL's
                // live `desired_replicas`; the immutable plan only renders the
                // candidate's starting (baseline) capacity.
                "replicas": runner.replicas.baseline,
                "selector": {"matchLabels": selector},
                "template": {
                    "metadata": {"labels": labels},
                    "spec": {
                        "terminationGracePeriodSeconds": TERMINATION_GRACE_PERIOD_SECONDS,
                        "initContainers": init_containers,
                        "automountServiceAccountToken": false,
                        "securityContext": {
                            "runAsNonRoot": true,
                            "runAsUser": RUN_AS_UID,
                            "runAsGroup": RUN_AS_GID,
                            "fsGroup": RUN_AS_GID,
                            "seccompProfile": {"type": "RuntimeDefault"}
                        },
                        "containers": containers,
                        "volumes": volumes
                    }
                }
            }
        });
        if let Some(config_map) = service_config_map {
            items.push(config_map);
        }
        items.push(resource);
    }
    Ok(json!({"apiVersion":"v1","kind":"List","items":items}))
}

fn env(name: &str, value: &str) -> Value {
    json!({"name":name,"value":value})
}
fn secret_env(name: &str, secret: &str, key: &str) -> Value {
    json!({"name":name,"valueFrom":{"secretKeyRef":{"name":secret,"key":key}}})
}
fn field_env(name: &str, field_path: &str) -> Value {
    json!({"name":name,"valueFrom":{"fieldRef":{"fieldPath":field_path}}})
}
