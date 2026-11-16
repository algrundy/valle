#!/usr/bin/env bash
# Start the local desktop and Wallace against the prepared k3s development stack.
set -Eeuo pipefail

root=$(CDPATH= cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
scripts="$root/scripts"
vux_root=${VUX_REPOSITORY_ROOT:-"$(dirname "$root")/vux"}
state=${VALLE_K3S_DEV_STATE_DIR:-"$root/.local-k3s"}
namespace=${VALLE_K3S_DEV_NAMESPACE:-valle-dev}
endpoint=http://127.0.0.1:50051
mode=${1:-desktop}

usage() {
  cat <<'HELP'
Usage: run-valle.sh [--check]
  Start Wallace and the Vux desktop on the existing Valle k3s stack.
  Reuse running VGate and VAPI services or start the ones that are missing.
  --check verifies catalog and fact reads plus OpenClaw discovery and exits.

Requires the prepared k3s dev cluster and deployed pdf-acquisition world.
Registers the two read-only Valle MCP tools in the current OpenClaw profile.
Closing Vux stops the VAPI and VGate instances started by this command.
HELP
}

case "$mode" in
  --help|-h) usage; exit 0 ;;
  desktop|--check) ;;
  *) usage >&2; exit 2 ;;
esac
[[ $# -le 1 ]] || { usage >&2; exit 2; }
die() { printf 'Valle startup: %s\n' "$*" >&2; exit 1; }
for command in cargo kubectl systemctl python3 curl jq flock openclaw wallace; do
  command -v "$command" >/dev/null || die "Missing $command"
done
[[ -x "$vux_root/run-vux.sh" ]] || die "Vux launcher missing at $vux_root/run-vux.sh"
[[ -s "$state/infra.env" && -s "$state/release.json" && -s "$state/signing.env" ]] ||
  die 'Prepare the k3s dev stack and signed release first. See docs/k3s-development.md.'

umask 077
exec 9>"$state/desktop-launch.lock"
flock -n 9 || die 'A Valle desktop launch is already running'

gate_running=false
api_running=false
systemctl --user is-active --quiet valle-dev-vgate.service && gate_running=true
systemctl --user is-active --quiet valle-dev-vapi.service && api_running=true
ports=()
if ! "$gate_running"; then ports+=(8443); fi
if ! "$api_running"; then ports+=(50051); fi
python3 - "${ports[@]}" <<'PY'
import socket
import sys

for port in map(int, sys.argv[1:]):
    try:
        connection = socket.create_connection(('127.0.0.1', port), timeout=0.5)
    except OSError:
        continue
    connection.close()
    raise SystemExit(f'Valle startup: port {port} is already in use')
PY

for resource in statefulset/postgres statefulset/nats statefulset/minio \
  deployment/valle-valled deployment/valle-vroster-pdf-acquisition; do
  kubectl -n "$namespace" --request-timeout=15s rollout status "$resource" --timeout=12s
done

printf 'Building the Valle desktop services\n'
(cd "$root" && cargo build --offline --locked -p vgate -p vapi -p wallace)

started=()
cleanup() {
  local status=$?
  trap - EXIT
  for unit in "${started[@]}"; do
    systemctl --user stop "$unit.service" 2>/dev/null || true
  done
  exit "$status"
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

if "$gate_running"; then
  curl -fsS --max-time 5 -o /dev/null http://127.0.0.1:8443/healthz ||
    die 'Running VGate did not pass its health check. See journalctl --user -u valle-dev-vgate.'
  printf 'Reusing running VGate\n'
else
  started=(valle-dev-vgate)
  "$scripts/composer-dev.sh" vgate
fi
if "$api_running"; then
  printf 'Reusing running VAPI\n'
else
  started+=(valle-dev-vapi)
  "$scripts/composer-dev.sh" vapi --facts
fi

# Vux's Wallace allowlist and the valle-mcp tool surface must change together.
vux_tools=$(node -p "require(process.argv[1]).scopedTools.join(',')" "$vux_root/desktop/wallace.cjs") \
  || die "Could not read the Wallace tool allowlist from $vux_root/desktop/wallace.cjs"
for tool in capabilities facts; do
  python3 "$scripts/mcp-smoke.py" --space facts-lab --vapi-url "$endpoint" --tool "$tool" --limit 1 --require-tools "$vux_tools"
done

wallace start
python3 - "$root/target/debug/valle-mcp" "$endpoint" <<'PY'
import json
from pathlib import Path
import subprocess
import sys

path = subprocess.check_output(['openclaw', 'config', 'file'], text=True).strip()
config = json.loads(Path(path).read_text())
names = ['valle_list_capabilities', 'valle_query_facts']
server = {
    'command': sys.argv[1],
    'env': {'VALLE_MCP_SPACE_ID': 'facts-lab', 'VALLE_MCP_VAPI_URL': sys.argv[2]},
    'requestTimeoutMs': 10000,
    'toolFilter': {'include': names},
}
existing = config.get('mcp', {}).get('servers', {}).get('valle')
if existing is not None and existing != server:
    raise SystemExit('Valle startup: review the existing OpenClaw valle server with openclaw mcp show valle')
allowed = config.get('tools', {}).get('alsoAllow', [])
merged = list(dict.fromkeys([*allowed, *(f'valle__{name}' for name in names)]))
if existing is None or merged != allowed:
    patch = {'mcp': {'servers': {'valle': server}}, 'tools': {'alsoAllow': merged}}
    subprocess.run(['openclaw', 'config', 'patch', '--stdin'], input=json.dumps(patch), text=True, check=True)
PY
openclaw mcp reload
openclaw mcp probe valle

if [[ "$mode" == --check ]]; then
  printf 'Valle catalog, fact query and OpenClaw discovery passed.\n'
else
  PUBLIC_VAPI_URL="$endpoint" VUX_VALLE_API_URL="$endpoint" PUBLIC_VUX_DEMO_MODE=0 \
    "$vux_root/run-vux.sh" 9>&-
fi
