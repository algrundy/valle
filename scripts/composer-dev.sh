#!/usr/bin/env bash
# Durable Vux compositions on the local k3s dev stack. DEVELOPMENT ONLY.
#
#   Vux builder --save--> Vapi --> compositions / composition_revisions (Postgres)
#   Vux Deploy(revision) --> Vapi loads that revision --> Valled inbox
#     (+ composition_submissions row) --> Valled daemon --> k3s Vworker
#   valled schedule --> job --> the deployed world
#
# Reuses scripts/k3s-dev.sh's backing services, signing key, CSV release
# (`k3s-dev.sh component`) and running Valled daemon. VGate, Vapi and Vux run
# as user units so they can be restarted independently; state and the VGate
# bearer token live in 0600 files under .local-k3s/composer.
#
# `space_id` is client-supplied: nothing here is tenant isolation.
set -euo pipefail

script_dir=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
valle_root=$(cd -- "$script_dir/.." && pwd)
parent=$(dirname "$valle_root")
state_root=${VALLE_K3S_DEV_STATE_DIR:-"$valle_root/.local-k3s"}
state="$state_root/composer"
vux_root=${VUX_REPOSITORY_ROOT:-"$parent/vux"}
vact_root=${VACT_REPOSITORY_ROOT:-"$parent/vact"}
namespace=${VALLE_K3S_DEV_NAMESPACE:-valle-dev}
vgate_bind=127.0.0.1:8443
vapi_address=127.0.0.1:50051
vux_port=5173
valled="$valle_root/target/debug/valled"

say() { printf '\n==> %s\n' "$*" >&2; }
die() { printf 'error: %s\n' "$*" >&2; exit 1; }
need() { command -v "$1" >/dev/null 2>&1 || die "install $1 first"; }
prepare_state() { mkdir -p "$state/runs"; chmod 700 "$state_root" "$state"; }
psql_dev() { kubectl -n "$namespace" exec postgres-0 -- psql -U valle -d valle -X "$@"; }

load_infra() {
  [[ -f "$state_root/infra.env" ]] || die "run 'scripts/k3s-dev.sh up' first"
  "$script_dir/k3s-dev.sh" forwards >/dev/null
  # shellcheck disable=SC1091
  source "$state_root/infra.env"
  export DATABASE_URL="postgres://valle:$POSTGRES_PASSWORD@127.0.0.1:5432/valle"
  export NATS_URL=nats://127.0.0.1:4222
  export MINIO_ENDPOINT=http://127.0.0.1:9000 MINIO_REGION=us-east-1 MINIO_ALLOW_HTTP=true
  export MINIO_ACCESS_KEY MINIO_SECRET_KEY
}

start_unit() { # unit envfile workdir command...
  local unit=$1 envfile=$2 workdir=$3; shift 3
  systemctl --user stop "$unit.service" 2>/dev/null || true
  systemctl --user reset-failed "$unit.service" 2>/dev/null || true
  systemd-run --user --unit="$unit" --collect --property=EnvironmentFile="$envfile" \
    --working-directory="$workdir" -- "$@" >/dev/null
}

wait_for() { # url label unit
  for _ in {1..90}; do
    curl -sS --max-time 1 -o /dev/null "$1" 2>/dev/null && return
    systemctl --user is-active --quiet "$3.service" ||
      { journalctl --user -u "$3" -n 40 --no-pager >&2; die "$2 exited"; }
    sleep 1
  done
  die "$2 did not answer at $1; see journalctl --user -u $3"
}

build() {
  say 'Building valled, vapi and vgate'
  (cd "$valle_root" && cargo build --locked -p valled -p vapi -p vgate) >&2
}

# VGate serves the composer's palette. It gets the CSV release that
# `k3s-dev.sh component` already signed, published and registered.
vgate() {
  need jq
  prepare_state
  [[ -f "$state_root/release.json" ]] || die "run 'scripts/k3s-dev.sh component' first"
  # shellcheck disable=SC1091
  source "$state_root/signing.env"
  umask 077
  [[ -s "$state/vgate-token" ]] || openssl rand -hex 32 > "$state/vgate-token"
  local hash
  hash=$("$valle_root/target/debug/vgate" hash-token "$(cat "$state/vgate-token")")
  cat > "$state/vgate.toml" <<TOML
[server]
bind = "$vgate_bind"
allow_http = true
database_url = "sqlite://$state/vgate.db?mode=rwc"
max_body_bytes = 1048576
request_timeout_seconds = 10

[[publishers]]
id = "composer-dev"
token_blake3 = "$hash"

[[trusted_signing_keys]]
key_id = "development"
public_key_base64 = "$VWORKER_DESCRIPTOR_PUBLIC_KEY"
TOML
  printf 'RUST_LOG=info\n' > "$state/vgate.env"
  say "Starting VGate on $vgate_bind (journalctl --user -u valle-dev-vgate)"
  start_unit valle-dev-vgate "$state/vgate.env" "$state" \
    "$valle_root/target/debug/vgate" serve --config "$state/vgate.toml"
  wait_for "http://$vgate_bind/healthz" VGate valle-dev-vgate
  local digest
  digest=$(jq -er '.descriptor_ref.object.digest.hex' "$state_root/release.json")
  curl -fsS -X POST "http://$vgate_bind/v1/component-releases" \
    -H "Authorization: Bearer $(cat "$state/vgate-token")" \
    -H 'Content-Type: application/json' -H "Idempotency-Key: $digest" \
    --data-binary @"$state_root/release.json" >&2
  printf '\n' >&2
}

vapi() {
  local mode=${1:-}
  [[ -z "$mode" || "$mode" == --facts ]] || die 'usage: composer-dev.sh vapi [--facts]'
  load_infra
  prepare_state
  umask 077
  local command=("$valle_root/target/debug/vapi")
  if [[ "$mode" == --facts ]]; then
    kubectl -n "$namespace" --request-timeout=10s get configmap valle-valled-env \
      -o jsonpath='{.data.VALLED_NATIVE_SERVICE_DESCRIPTORS_JSON}' > "$state/native-services.json"
    command=("$(command -v python3)" "$script_dir/wallace-query-dev.py" serve --full-vapi)
  fi
  {
    printf "VAPI_ADDRESS='%s'\n" "$vapi_address"
    printf "VAPI_VGATE_ENDPOINT='http://%s'\n" "$vgate_bind"
    printf "VAPI_VGATE_TOKEN='%s'\n" "$(cat "$state/vgate-token")"
    printf "VAPI_DATABASE_URL='%s'\n" "$DATABASE_URL"
    printf "VAPI_LOCAL_SCHEDULING='true'\n"
    printf "VAPI_PAGE_INDEX_DIR='%s'\n" "$state_root/page-search/index"
    if [[ -s "$state_root/fec/reader.json" ]]; then
      printf "VAPI_FEC_READER_CONFIG='%s'\n" "$state_root/fec/reader.json"
    fi
    printf "MINIO_ENDPOINT='%s'\nMINIO_REGION='us-east-1'\nMINIO_ALLOW_HTTP='true'\n" "$MINIO_ENDPOINT"
    printf "MINIO_ACCESS_KEY='%s'\nMINIO_SECRET_KEY='%s'\n" "$MINIO_ACCESS_KEY" "$MINIO_SECRET_KEY"
    if [[ "$mode" == --facts ]]; then
      printf "VAPI_NATIVE_SERVICE_DESCRIPTORS_FILE='%s'\n" "$state/native-services.json"
      printf "VALLE_K3S_DEV_NAMESPACE='%s'\nVALLE_K3S_DEV_STATE_DIR='%s'\n" "$namespace" "$state_root"
      if [[ -n ${KUBECONFIG:-} ]]; then printf "KUBECONFIG='%s'\n" "$KUBECONFIG"; fi
    fi
    printf "RUST_LOG='vapi=info,info'\n"
  } > "$state/vapi.env"
  say "Starting Vapi on $vapi_address (journalctl --user -u valle-dev-vapi)"
  start_unit valle-dev-vapi "$state/vapi.env" "$valle_root" "${command[@]}"
  wait_for "http://$vapi_address" Vapi valle-dev-vapi
}

vux() {
  [[ -d "$vux_root/node_modules" ]] || (cd "$vux_root" && npm ci)
  prepare_state
  printf "PUBLIC_VAPI_URL='http://%s'\nPUBLIC_VUX_DEMO_MODE='0'\nPATH='%s'\n" \
    "$vapi_address" "$PATH" > "$state/vux.env"
  say "Starting Vux on 127.0.0.1:$vux_port (journalctl --user -u valle-dev-vux)"
  start_unit valle-dev-vux "$state/vux.env" "$vux_root" \
    "$(command -v npm)" run dev -- --host 127.0.0.1 --port "$vux_port" --strictPort
  wait_for "http://127.0.0.1:$vux_port" Vux valle-dev-vux
}

stop() {
  for unit in valle-dev-vux valle-dev-vapi valle-dev-vgate; do
    systemctl --user stop "$unit.service" 2>/dev/null || true
  done
  say 'Stopped Vux, Vapi and VGate; drafts stay in Postgres'
}

# Submit one CSV document to a composer-deployed world through the existing
# `valled schedule` path.
schedule() { # world_id system_id [idempotency-key]
  local world=${1:?world id} system=${2:?system id} key=${3:-}
  need jq
  load_infra
  local input="$vact_root/fixtures/companies.csv"
  [[ -f "$input" ]] || die "missing $input"
  key=${key:-"composer-$world-$(sha256sum "$input" | cut -c1-16)"}
  local dir="$state/runs/$key"
  mkdir -p "$dir"
  "$valled" dev-ingress upload --file "$input" \
    --expect-sha256 "$(sha256sum "$input" | cut -d' ' -f1)" \
    --bucket valle-evidence --prefix inputs --extension .csv \
    --media-type text/csv --contract document.csv > "$dir/ingress.json"
  local stamp; stamp=$(date -u +%Y%m%dT%H%M%SZ)
  jq -n --arg world "$world" --arg system "$system" --arg key "$key" --arg stamp "$stamp" \
    --slurpfile ingress "$dir/ingress.json" '{
      world_id: $world, system_id: $system,
      execution_id: "composer-exec-\($stamp)", trace_id: "composer-trace-\($stamp)",
      idempotency_key: $key, inputs: [$ingress[0].typed_object_ref]}' > "$dir/work.json"
  say "Scheduling $system in $world (idempotency key $key)"
  "$valled" schedule --file "$dir/work.json" | tee "$dir/schedule-$stamp.json"
}

# Which saved drawing is running in this world? The promoted deployment ->
# the submission for its manifest -> the composition revision it recorded.
provenance() { # world_id
  local world=${1:?world id}
  [[ $world =~ ^[A-Za-z0-9._-]+$ ]] || die "not a world id: $world"
  psql_dev -x -c "
    SELECT d.system_id AS world_id, d.id AS deployment_id, d.revision AS deployment_revision,
           d.status AS deployment_status, d.activation_state,
           s.id AS submission_id, s.status AS submission_status, s.created_at AS submitted_at,
           cs.space_id, cs.composition_id, cs.revision AS composition_revision,
           cs.content_digest, cs.composition_digest, r.title, r.created_at AS revision_saved_at
    FROM system_deployments d
    JOIN LATERAL (
      SELECT * FROM virlang_submissions s
      WHERE s.manifest_digest = d.manifest_digest AND s.created_at <= d.created_at
      ORDER BY s.created_at DESC LIMIT 1) s ON true
    JOIN composition_submissions cs ON cs.submission_id = s.id
    JOIN composition_revisions r
      ON (r.space_id, r.composition_id, r.revision) = (cs.space_id, cs.composition_id, cs.revision)
    WHERE d.system_id = '$world'
    ORDER BY d.revision DESC"
}

revisions() { # space_id composition_id
  local space=${1:?space id} id=${2:?composition id}
  [[ "$space$id" =~ ^[A-Za-z0-9._-]+$ ]] || die 'ids must be [A-Za-z0-9._-]'
  psql_dev -c "
    SELECT r.revision, r.title, left(r.content_digest, 16) AS content_digest,
           length(r.layout) AS layout_bytes, r.created_at,
           (SELECT string_agg(cs.submission_id::text, ', ') FROM composition_submissions cs
             WHERE (cs.space_id, cs.composition_id, cs.revision) = (r.space_id, r.composition_id, r.revision)) AS submissions
    FROM composition_revisions r
    WHERE r.space_id = '$space' AND r.composition_id = '$id'
    ORDER BY r.revision"
}

case ${1:-} in
  build) build ;;
  up) build; vgate; vapi; vux ;;
  vgate) vgate ;;
  vapi) vapi "${@:2}" ;;
  vux) vux ;;
  restart) vapi; vux ;;
  stop) stop ;;
  schedule) shift; schedule "$@" ;;
  provenance) shift; provenance "$@" ;;
  revisions) shift; revisions "$@" ;;
  *) cat >&2 <<'HELP'
Usage: scripts/composer-dev.sh COMMAND
  up                     Build, then start VGate (with the CSV release), Vapi and Vux
  restart                Restart Vapi and Vux (drafts must survive this)
  stop                   Stop Vux, Vapi and VGate
  schedule WORLD SYSTEM [KEY]  Upload companies.csv and run `valled schedule`
  provenance WORLD_ID    Trace a world's deployments back to saved composition revisions
  revisions SPACE ID     List a composition's saved revisions and their submissions
HELP
     [[ $# -eq 0 || ${1:-} == help ]] || exit 2 ;;
esac
