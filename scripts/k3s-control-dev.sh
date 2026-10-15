#!/usr/bin/env bash
# DEVELOPMENT ONLY: put the existing Valle control plane in k3s.
set -euo pipefail
script_dir=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
root=$(cd -- "$script_dir/.." && pwd)
state_root=${VALLE_K3S_DEV_STATE_DIR:-"$root/.local-k3s"}
state="$state_root/control"
namespace=${VALLE_K3S_DEV_NAMESPACE:-valle-dev}
world=${VALLE_PIPELINE_WORLD:-ch-robinson-complaint}
registry=${VALLE_DEV_REGISTRY:-localhost:5000}
roster="valle-vroster-$world"
[[ "$world" =~ ^[a-z0-9][a-z0-9-]{0,39}$ ]] || { echo 'world must be a short Kubernetes-safe id' >&2; exit 1; }
umask 077
mkdir -p "$state"
kc() { kubectl --namespace "$namespace" "$@"; }

images() {
  (cd "$root" && cargo build --locked -p valled -p vroster)
  local context
  context=$(mktemp -d "$state/image.XXXXXX")
  trap 'rm -rf -- "$context"' EXIT
  strip -o "$context/valled" "$root/target/debug/valled"
  strip -o "$context/vroster" "$root/target/debug/vroster"
  cp -L "$(command -v kubectl)" "$context/kubectl"
  cp -L "$(command -v nats)" "$context/nats"
  cp /etc/ssl/certs/ca-certificates.crt "$context/ca-certificates.crt"
  chmod 755 "$context/valled" "$context/vroster" "$context/kubectl" "$context/nats"
  chmod 644 "$context/ca-certificates.crt"
  if ! podman container exists valle-dev-registry; then
    podman run -d --name valle-dev-registry --restart=always \
      -p 127.0.0.1:5000:5000 -v valle-dev-registry:/var/lib/registry \
      docker.io/library/registry:2 >/dev/null
  fi
  podman start valle-dev-registry >/dev/null
  local tag="$registry/valle/control:dev"
  podman build --pull=never --network=none -t "$tag" -f "$root/crates/valled/Dockerfile" "$context"
  podman push -q --tls-verify=false --digestfile "$state/image.digest" "$tag"
  printf '%s/valle/control@%s\n' "$registry" "$(cat "$state/image.digest")" > "$state/image.txt"
  rm -rf -- "$context"
  trap - EXIT
}

render() {
  python3 "$script_dir/k3s-control-manifests.py" --state-root "$state_root" \
    --namespace "$namespace" --world "$world" --phase "$1"
}

deploy() {
  [[ -s "$state/image.txt" ]] || { echo "run '$0 images' first" >&2; exit 1; }
  kc get statefulset postgres nats minio >/dev/null
  kc get secret valle-minio valle-worker-runtime >/dev/null
  # Refuse a second controller rather than silently leave the old process running.
  for unit in valle-dev-valled valle-dev-vroster-ch-robinson; do
    if systemctl --user is-active --quiet "$unit.service"; then
      echo "stop the old host controller $unit.service before deploying" >&2; exit 1
    fi
  done
  render control
  kc apply -f "$state/control.json"
  kc rollout status deployment/valle-valled --timeout=240s
  if [[ "$world" == ch-robinson-complaint ]]; then
    local source="$root/crates/valled/examples/ch-robinson/ch-robinson.val" key
    key="ch-robinson-world-$(sha256sum "$source" "$state_root/ch-robinson/native-services.json" | sha256sum | cut -c1-16)"
    kc exec -i deployment/valle-valled -- sh -c 'cat > /tmp/pipeline.val' < "$source"
    kc exec deployment/valle-valled -- valled submit --file /tmp/pipeline.val \
      --idempotency-key "$key" --wait-seconds 300 > "$state/submission.json"
    jq -e '.wait.result.status == "compiled"' "$state/submission.json" >/dev/null
    kc exec deployment/valle-valled -- rm /tmp/pipeline.val
  fi
  kc exec deployment/valle-valled -- valled workflow-plan --world-id "$world" > "$state/workflow-plan.json.tmp"
  mv "$state/workflow-plan.json.tmp" "$state/workflow-plan.json"
  # Separate schema histories; create Vroster's database only when absent.
  if [[ $(kc exec postgres-0 -- psql -U valle -d valle -tAc "SELECT 1 FROM pg_database WHERE datname = 'vroster'") != 1 ]]; then
    kc exec postgres-0 -- psql -U valle -d valle -c 'CREATE DATABASE vroster'
  fi
  render workflow
  kc apply -f "$state/workflow.json"
  kc rollout status "deployment/$roster" --timeout=240s
  status
}

status() {
  kc get deployment,pods -l app.kubernetes.io/part-of=valle-control
  kc exec "deployment/$roster" -- vroster --config /etc/valle/vroster.json status
}

# Deployment and proof mutate shared state; never run them concurrently.
case ${1:-help} in
  images|deploy|prove)
    exec 9>"$state/operation.lock"
    flock -n 9 || { echo 'another control deployment or proof is running' >&2; exit 1; } ;;
esac

case ${1:-help} in
  images) images ;;
  deploy) deploy ;;
  status) status ;;
  prove) python3 "$script_dir/k3s-pipeline-proof.py" --state-root "$state_root" --namespace "$namespace" --world "$world" "${@:2}" ;;
  *) echo 'Usage: scripts/k3s-control-dev.sh images|deploy|status|prove [--restart-router]'
     echo 'Requires the existing k3s-dev infrastructure, runtime secrets and C.H. Robinson assets.' ;;
esac
