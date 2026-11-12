#!/usr/bin/env python3
"""Render DEVELOPMENT manifests. Secret-bearing output stays in 0600 local files."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import shlex
from urllib.parse import quote


def obj(kind, name, namespace, **fields):
    api = {"Deployment": "apps/v1", "Role": "rbac.authorization.k8s.io/v1",
           "RoleBinding": "rbac.authorization.k8s.io/v1"}.get(kind, "v1")
    return {"apiVersion": api, "kind": kind, "metadata": {
        "name": name, "namespace": namespace, "labels": {
            # Must differ from managed-by=valled, which the orphan sweeper owns.
            "app.kubernetes.io/managed-by": "valle-bootstrap",
            "app.kubernetes.io/part-of": "valle-control"}}, **fields}


def render(state_root, namespace, world, phase):
    state = state_root / "control"
    example = state_root / "ch-robinson"
    image = (state / "image.txt").read_text().strip()
    if "@sha256:" not in image:
        raise ValueError("control image must be pinned by digest")
    infra = {}
    for line in (state_root / "infra.env").read_text().splitlines():
        if line and not line.startswith("#"):
            key, value = line.split("=", 1)
            infra[key] = shlex.split(value)[0]
    pg = f"postgres://valle:{quote(infra['POSTGRES_PASSWORD'], safe='')}@postgres.{namespace}.svc.cluster.local:5432"
    nats = f"nats://nats.{namespace}.svc.cluster.local:4222"
    minio = f"http://minio.{namespace}.svc.cluster.local:9000"
    common = {"NATS_URL": nats, "RUST_LOG": "info"}
    secret = {"MINIO_ACCESS_KEY": infra["MINIO_ACCESS_KEY"], "MINIO_SECRET_KEY": infra["MINIO_SECRET_KEY"]}

    def deployment(name, command, config, env_secret, volumes=(), mounts=(), service_account=None, probe=None):
        labels = {"app.kubernetes.io/name": name, "app.kubernetes.io/part-of": "valle-control"}
        container = {"name": name, "image": image, "imagePullPolicy": "IfNotPresent",
                     "command": command, "envFrom": [{"configMapRef": {"name": config}}, {"secretRef": {"name": env_secret}}],
                     "resources": {"requests": {"cpu": "50m", "memory": "128Mi"}, "limits": {"memory": "1Gi"}},
                     "securityContext": {"allowPrivilegeEscalation": False, "readOnlyRootFilesystem": True,
                                         "capabilities": {"drop": ["ALL"]}},
                     "volumeMounts": [{"name": "tmp", "mountPath": "/tmp"}, *mounts]}
        if probe:
            container["startupProbe"] = {"exec": {"command": probe}, "periodSeconds": 5, "timeoutSeconds": 15, "failureThreshold": 48}
            container["readinessProbe"] = {"exec": {"command": probe}, "periodSeconds": 10, "timeoutSeconds": 15, "failureThreshold": 3}
        spec = {"automountServiceAccountToken": bool(service_account), "containers": [container],
                "terminationGracePeriodSeconds": 30,
                "securityContext": {"runAsNonRoot": True, "runAsUser": 10001, "runAsGroup": 10001, "fsGroup": 10001,
                                    "seccompProfile": {"type": "RuntimeDefault"}},
                "volumes": [{"name": "tmp", "emptyDir": {}}, *volumes]}
        if service_account:
            spec["serviceAccountName"] = service_account
        return obj("Deployment", name, namespace, spec={"replicas": 1, "strategy": {"type": "Recreate"},
            "selector": {"matchLabels": {"app.kubernetes.io/name": name}},
            "template": {"metadata": {"labels": labels}, "spec": spec}})

    if phase == "control":
        config = {**common, "MINIO_ENDPOINT": minio, "MINIO_REGION": "us-east-1", "MINIO_ALLOW_HTTP": "true",
                  "VALLE_WORKER_IMAGE": "localhost/valle/vworker:dev", "VALLE_PLAN_BUCKET": "valle-plans",
                  "VALLE_KUBERNETES_NAMESPACE": namespace, "VALLE_CONTAINER_NATS_URL": nats,
                  "VALLE_CONTAINER_MINIO_ENDPOINT": minio, "VALLE_MINIO_SECRET": "valle-minio",
                  "VALLE_RUNTIME_SECRET": "valle-worker-runtime",
                  "VWORKER_MINIO_READ_ROUTES": "primary:valle-plans,primary:valle-components,primary:valle-evidence",
                  "VWORKER_OUTPUT_BUCKET": "valle-results", "VALLED_INGRESS_MODE": "insecure-development-open-tcp",
                  "VALLED_ACTIVATION_TIMEOUT_SECONDS": "240", "VALLE_K3S_ROLLOUT_TIMEOUT_SECONDS": "210",
                  "VALLED_READY_FILE": "/tmp/valled-ready",
                  # Valled starts one Vroster per routed deployment from this image.
                  "VALLE_ROUTER_IMAGE": image, "VALLE_ROUTER_ALLOW_INSECURE_DEVELOPMENT": "true",
                  "VALLED_NATIVE_SERVICE_DESCRIPTORS_JSON": json.dumps(json.loads((example / "native-services.json").read_text())),
                  "VALLED_SERVICE_RESOURCES_FILE": "/etc/valle-resources/service-resources.json",
                  "VALLED_SERVICE_RECIPIENT_KEY_ID": "development",
                  "VALLED_SERVICE_RECIPIENT_KEYS_JSON": json.dumps({"development": (state_root / "service-recipient.txt").read_text().strip()})}
        docs = [obj("ServiceAccount", "valle-valled", namespace),
                obj("Role", "valle-valled", namespace, rules=[
                    {"apiGroups": ["apps"], "resources": ["deployments"], "verbs": ["get", "list", "watch", "create", "update", "patch", "delete"]},
                    {"apiGroups": [""], "resources": ["configmaps"], "verbs": ["get", "list", "create", "update", "patch", "delete"]},
                    {"apiGroups": [""], "resources": ["pods"], "verbs": ["get", "list", "watch"]}]),
                obj("RoleBinding", "valle-valled", namespace,
                    roleRef={"apiGroup": "rbac.authorization.k8s.io", "kind": "Role", "name": "valle-valled"},
                    subjects=[{"kind": "ServiceAccount", "name": "valle-valled", "namespace": namespace}]),
                obj("ConfigMap", "valle-valled-env", namespace, data=config),
                obj("Secret", "valle-valled-env", namespace, type="Opaque", stringData={**secret, "DATABASE_URL": pg + "/valle"}),
                obj("Secret", "valle-vroster-db", namespace, type="Opaque", stringData={"DATABASE_URL": pg + "/vroster"}),
                obj("Secret", "valle-valled-resources", namespace, type="Opaque",
                    stringData={"service-resources.json": (example / "service-resources.json").read_text()}),
                deployment("valle-valled", ["valled", "run"], "valle-valled-env", "valle-valled-env",
                    volumes=[{"name": "resources", "secret": {"secretName": "valle-valled-resources", "defaultMode": 0o440}}],
                    mounts=[{"name": "resources", "mountPath": "/etc/valle-resources", "readOnly": True}],
                    service_account="valle-valled", probe=["/bin/sh", "-c", "test -s /tmp/valled-ready"])]
    else:
        plan = json.loads((state / "workflow-plan.json").read_text())
        if plan["world_id"] != world or not plan["routes"]:
            raise ValueError("expected a routed workflow for the requested world")
        name = "valle-vroster-" + world
        roster = {"schema_version": 1, "deployment_id": plan["deployment_id"], "namespace": world,
                  "batch_size": 10, "poll_interval_seconds": 15,
                  "routes": {"unused-target-inventory": {"subject": f"valle.vroster.{world}.targets"}}}
        cmd = ["vroster", "--config", "/etc/valle/vroster.json"]
        dep = deployment(name, [*cmd, "serve-workflow", "--plan", "/etc/valle/workflow-plan.json"], name + "-env", name + "-env",
            volumes=[{"name": "plan", "configMap": {"name": name + "-plan"}}],
            mounts=[{"name": "plan", "mountPath": "/etc/valle", "readOnly": True}],
            probe=[*cmd, "health", "--plan", "/etc/valle/workflow-plan.json"])
        init = dict(dep["spec"]["template"]["spec"]["containers"][0])
        for key in ("readinessProbe", "startupProbe"):
            init.pop(key, None)
        init.update(name="migrate", command=[*cmd, "migrate"])
        dep["spec"]["template"]["spec"]["initContainers"] = [init]
        docs = [obj("ConfigMap", name + "-env", namespace, data={**common, "VROSTER_ALLOW_INSECURE_DEVELOPMENT": "true"}),
                obj("Secret", name + "-env", namespace, type="Opaque", stringData={"DATABASE_URL": pg + "/vroster"}),
                obj("ConfigMap", name + "-plan", namespace, data={"workflow-plan.json": json.dumps(plan), "vroster.json": json.dumps(roster)}), dep]
    # ConfigMap/Secret values are read at startup. Changing a pinned plan or
    # environment must roll the process, even when the image digest is unchanged.
    revision = hashlib.sha256(json.dumps([d for d in docs if d["kind"] != "Deployment"],
                                         sort_keys=True).encode()).hexdigest()
    for document in docs:
        if document["kind"] == "Deployment":
            document["spec"]["template"]["metadata"]["annotations"] = {"valle.dev/config-digest": revision}
    destination = state / (phase + ".json")
    fd = os.open(destination, os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600)
    with os.fdopen(fd, "w") as output:
        json.dump({"apiVersion": "v1", "kind": "List", "items": docs}, output, indent=2)
    os.chmod(destination, 0o600)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--state-root", required=True, type=Path)
    parser.add_argument("--namespace", required=True)
    parser.add_argument("--world", required=True)
    parser.add_argument("--phase", choices=["control", "workflow"], required=True)
    args = parser.parse_args()
    render(args.state_root, args.namespace, args.world, args.phase)
