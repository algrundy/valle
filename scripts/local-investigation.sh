#!/usr/bin/env bash
# One terminal entry point for Valle's local investigation stack.
# Development only: reuses the k3s, CH Robinson, and composer launchers.
set -Eeuo pipefail

script_dir=$(CDPATH= cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
valle_root=$(CDPATH= cd -- "$script_dir/.." && pwd)
vux_root=${VUX_REPOSITORY_ROOT:-"$(dirname "$valle_root")/vux"}
state_root=${VALLE_K3S_DEV_STATE_DIR:-"$valle_root/.local-k3s"}
namespace=${VALLE_K3S_DEV_NAMESPACE:-valle-dev}
complaint_state="$state_root/ch-robinson"
snoop_unit=valle-dev-snoop

say() { printf '\n==> %s\n' "$*" >&2; }
die() { printf 'error: %s\n' "$*" >&2; exit 1; }
need() { command -v "$1" >/dev/null 2>&1 || die "missing $1"; }

usage() {
  cat <<'HELP'
Usage: scripts/local-investigation.sh COMMAND

  up             Start the full local stack, then open the Vux desktop
  servers        Start the full local stack without opening Electron
  desktop        Open Electron against the already-running local stack
  run-complaint  Run the stored CH Robinson complaint through the deployed world
  status         Show local service, pod, and endpoint status
  down           Stop local user services; preserve cluster data and deployments

The stack includes k3s PostgreSQL/NATS/MinIO, the published CSV component,
Valled, Vworker with Vextract and Vprose, Vroster, VGate, VAPI, Snoop, the Vux
builder, and the Vux desktop. First startup builds images and may ask sudo to
import Vworker into k3s. The builder's current CSV world cannot yet schedule
an input because its generated contract name does not match the component's.
The separate CH Robinson world can run with `run-complaint`.
HELP
}

preflight() {
  for tool in kubectl k3s podman cargo npm jq curl systemctl systemd-run; do need "$tool"; done
  [[ -f "$vux_root/package.json" ]] || die "Vux not found at $vux_root"
  kubectl get nodes >/dev/null || die 'k3s is not reachable; start k3s first'
}

start_snoop() {
  say 'Starting Snoop request timelines'
  (cd "$valle_root" && cargo build --quiet --locked -p snoop)
  systemctl --user stop "$snoop_unit.service" 2>/dev/null || true
  systemctl --user reset-failed "$snoop_unit.service" 2>/dev/null || true
  systemd-run --user --unit="$snoop_unit" --collect \
    --working-directory="$valle_root" -- \
    "$valle_root/target/debug/snoop" --nats-url nats://127.0.0.1:4222 \
    serve --listen 127.0.0.1:8088 >/dev/null
  for _ in {1..60}; do
    curl -fsS --max-time 1 http://127.0.0.1:8088/health/ready >/dev/null 2>&1 && return
    if ! systemctl --user is-active --quiet "$snoop_unit.service"; then
      journalctl --user -u "$snoop_unit" -n 30 --no-pager >&2 || true
      die 'Snoop exited during startup'
    fi
    sleep 1
  done
  die "Snoop did not become ready; inspect journalctl --user -u $snoop_unit"
}

servers() {
  preflight
  say 'Starting k3s PostgreSQL, NATS, MinIO, and host forwards'
  "$script_dir/k3s-dev.sh" up

  if [[ ! -s "$state_root/release.json" ]]; then
    say 'Publishing the CSV WASM release for the builder catalog'
    "$script_dir/k3s-dev.sh" component
  fi

  if [[ ! -s "$complaint_state/workflow-plan.json" ]]; then
    if [[ ! -s "$state_root/vworker.oci" ]]; then
      say 'Building the Vworker image for k3s'
      "$script_dir/k3s-dev.sh" image
    fi
    say 'Importing Vworker into k3s'
    "$script_dir/k3s-dev.sh" import-image
    say 'Deploying the CH Robinson Vextract → Vprose world'
    "$script_dir/ch-robinson-dev.sh" setup
  else
    say 'Reusing the existing CH Robinson deployment and restarting its controllers'
    "$script_dir/ch-robinson-dev.sh" daemon
    "$script_dir/ch-robinson-dev.sh" roster
    kubectl -n "$namespace" wait --for=condition=Ready pod \
      -l valle.dev/world-id=ch-robinson-complaint --timeout=180s >/dev/null ||
      die 'CH Robinson pods are not ready; inspect scripts/ch-robinson-dev.sh status'
  fi

  say 'Starting VGate, Postgres-backed VAPI, and the live Vux builder'
  "$script_dir/composer-dev.sh" up
  start_snoop
  say 'Local stack is ready. Snoop currently replays Vtrace requests; pipeline topology telemetry is future work.'
  say 'Builder: http://127.0.0.1:5173/build   VAPI: http://127.0.0.1:50051   Snoop: http://127.0.0.1:8088'
}

desktop() {
  need jq
  [[ -f "$vux_root/package.json" ]] || die "Vux not found at $vux_root"
  curl -sS --max-time 2 http://127.0.0.1:50051 >/dev/null 2>&1 ||
    die "VAPI is not running; run '$0 servers' first"
  export PUBLIC_VAPI_URL=http://127.0.0.1:50051
  export VUX_VALLE_API_URL=http://127.0.0.1:50051
  export PUBLIC_VUX_DEMO_MODE=0
  if [[ -s "$complaint_state/native-services.json" ]]; then
    export VALLED_NATIVE_SERVICE_DESCRIPTORS_JSON
    VALLED_NATIVE_SERVICE_DESCRIPTORS_JSON=$(jq -c . "$complaint_state/native-services.json")
  fi
  say 'Starting the Vux local inbox and opening Electron'
  exec "$vux_root/scripts/vux-local.sh" start
}

status() {
  need kubectl
  kubectl -n "$namespace" get pods -o wide
  for unit in valle-dev-valled valle-dev-vroster-ch-robinson valle-dev-vgate valle-dev-vapi valle-dev-vux "$snoop_unit"; do
    printf '%-34s %s\n' "$unit" "$(systemctl --user is-active "$unit.service" 2>/dev/null || true)"
  done
  for service in 'VAPI http://127.0.0.1:50051' 'Vux http://127.0.0.1:5173' 'Snoop http://127.0.0.1:8088/health/ready'; do
    label=${service%% http*}
    url=${service#* }
    if curl -sS --max-time 2 "$url" >/dev/null 2>&1; then
      printf '%-34s reachable\n' "$label"
    else
      printf '%-34s unavailable\n' "$label"
    fi
  done
}

case ${1:-help} in
  up) servers; desktop ;;
  servers) servers ;;
  desktop) desktop ;;
  run-complaint) shift; "$script_dir/ch-robinson-dev.sh" run "$@" ;;
  status) status ;;
  down)
    "$script_dir/composer-dev.sh" stop
    "$script_dir/ch-robinson-dev.sh" down
    systemctl --user stop "$snoop_unit.service" 2>/dev/null || true
    say 'Local user services stopped; k3s data, pods, and the Vux inbox remain'
    ;;
  help|-h|--help) usage ;;
  *) usage >&2; exit 2 ;;
esac
