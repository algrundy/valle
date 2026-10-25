#!/usr/bin/env bash
set -Eeuo pipefail

script_dir=$(CDPATH= cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
valle_root=$(CDPATH= cd -- "$script_dir/.." && pwd)
vux_root=${VUX_ROOT:-"$valle_root/../vux"}
state_dir=${VUX_BUILDER_STATE_DIR:-"$valle_root/.local-vux-builder"}
mode=${1:-demo}

vux_host=${VUX_HOST:-127.0.0.1}
vux_port=${VUX_PORT:-5173}
vapi_address=${VAPI_ADDRESS:-127.0.0.1:50051}
vapi_url=${PUBLIC_VAPI_URL:-"http://$vapi_address"}
vgate_endpoint=${VAPI_VGATE_ENDPOINT:-http://127.0.0.1:8443}

child_pids=()

say() {
  printf '\n==> %s\n' "$*"
}

die() {
  printf 'error: %s\n' "$*" >&2
  exit 1
}

require_command() {
  command -v "$1" >/dev/null 2>&1 || die "required command '$1' is not installed"
}

cleanup() {
  status=$?
  trap - EXIT INT TERM
  if ((${#child_pids[@]})); then
    kill "${child_pids[@]}" 2>/dev/null || true
    wait "${child_pids[@]}" 2>/dev/null || true
  fi
  exit "$status"
}

wait_for_url() {
  url=$1
  label=$2
  attempts=0
  until curl -sS --max-time 1 --output /dev/null "$url" 2>/dev/null; do
    attempts=$((attempts + 1))
    if ((attempts >= 60)); then
      die "$label did not become reachable at $url; see $state_dir for logs"
    fi
    sleep 1
  done
}

ensure_frontend_dependencies() {
  [[ -f "$vux_root/package.json" ]] || die "Vux repository missing at $vux_root (set VUX_ROOT if it lives elsewhere)"
  require_command npm
  if [[ ! -d "$vux_root/node_modules" ]]; then
    say "Installing Vux dependencies"
    (cd "$vux_root" && npm ci)
  fi
}

start_vgate_if_needed() {
  if curl -fsS --max-time 1 "$vgate_endpoint/healthz" >/dev/null 2>&1; then
    say "Using VGate at $vgate_endpoint"
    return
  fi

  [[ -n "${VGATE_CONFIG:-}" ]] || die \
    "VGate is not reachable at $vgate_endpoint. Start it first, or set VGATE_CONFIG to a configured vgate.toml so this script can start it."
  [[ -f "$VGATE_CONFIG" ]] || die "VGATE_CONFIG does not exist: $VGATE_CONFIG"

  say "Starting VGate"
  (
    cd "$valle_root"
    exec cargo run --locked -p vgate -- serve --config "$VGATE_CONFIG"
  ) >"$state_dir/vgate.log" 2>&1 &
  child_pids+=("$!")
  wait_for_url "$vgate_endpoint/healthz" VGate
}

start_vapi() {
  : "${VAPI_VGATE_TOKEN:?Set VAPI_VGATE_TOKEN to the raw bearer token configured for VGate}"

  say "Starting VAPI"
  (
    cd "$valle_root"
    export VAPI_ADDRESS="$vapi_address"
    export VAPI_VGATE_ENDPOINT="$vgate_endpoint"
    exec cargo run --locked -p vapi
  ) >"$state_dir/vapi.log" 2>&1 &
  child_pids+=("$!")
  wait_for_url "$vapi_url" VAPI
}

show_catalog_state() {
  response_file="$state_dir/component-map.json"
  if ! curl -fsS \
    -H "Authorization: Bearer $VAPI_VGATE_TOKEN" \
    "$vgate_endpoint/v1/component-map" \
    -o "$response_file"; then
    die "VGate is healthy but rejected the component catalog request; check the token and $state_dir/vgate.log"
  fi

  if command -v jq >/dev/null 2>&1; then
    component_count=$(jq 'length' "$response_file")
    say "VGate exposes $component_count current component release(s)"
    if [[ "$component_count" == 0 ]]; then
      printf '%s\n' \
        'The live palette will be empty until Vact/Sact publishes signed releases to VGate.' \
        'Use demo mode if you want to exercise the editor before those releases exist.'
    fi
  fi
}

run_vux() {
  demo=$1
  say "Starting Vux"
  printf '%s\n' \
    "Builder: http://$vux_host:$vux_port/build/sec-research/my-pilot" \
    "Facts:   http://$vux_host:$vux_port/facts/sec-research" \
    'Press Ctrl-C here to stop everything started by this script.'

  (
    cd "$vux_root"
    export PUBLIC_VAPI_URL="$vapi_url"
    export PUBLIC_VUX_DEMO_MODE="$demo"
    exec npm run dev -- --host "$vux_host" --port "$vux_port"
  ) >"$state_dir/vux.log" 2>&1 &
  child_pids+=("$!")
  wait_for_url "http://$vux_host:$vux_port" Vux
  wait "${child_pids[-1]}"
}

usage() {
  cat <<'EOF'
Usage: ./scripts/vux-builder.sh [demo|live]

  demo  Start Vux with the explicit fixture catalog. This is the default.
        It exercises editing, port-to-port wiring, facts, validation, and
        undo/redo. Deployment is intentionally disabled.

  live  Start the real VGate -> VAPI -> Vux path. VGate must already be
        healthy, or VGATE_CONFIG must point to a configured vgate.toml.
        VAPI_VGATE_TOKEN is required. Set VAPI_DATABASE_URL as well to keep
        saved drafts (as immutable revisions) in Valled's PostgreSQL and to
        let Deploy submit a saved revision into Valled's inbox. Without it,
        drafts live in Vapi's memory and are lost when it restarts.

Examples:
  ./scripts/vux-builder.sh demo

  VAPI_VGATE_TOKEN='your-raw-local-token' \
  VGATE_CONFIG='/absolute/path/to/vgate.toml' \
  ./scripts/vux-builder.sh live

  VAPI_VGATE_TOKEN='your-raw-local-token' \
  VAPI_DATABASE_URL='postgres://valle:valle@127.0.0.1:5432/valle' \
  ./scripts/vux-builder.sh live
EOF
}

mkdir -p "$state_dir"
trap cleanup EXIT INT TERM
require_command curl
ensure_frontend_dependencies

case "$mode" in
  demo)
    run_vux 1
    ;;
  live)
    require_command cargo
    : "${VAPI_VGATE_TOKEN:?Set VAPI_VGATE_TOKEN to the raw bearer token configured for VGate}"
    start_vgate_if_needed
    show_catalog_state
    start_vapi
    if [[ -z "${VAPI_DATABASE_URL:-}" ]]; then
      say "Authoring is live; deployment is disabled because VAPI_DATABASE_URL is unset"
    fi
    run_vux 0
    ;;
  -h|--help|help)
    usage
    ;;
  *)
    usage >&2
    die "unknown mode: $mode"
    ;;
esac
