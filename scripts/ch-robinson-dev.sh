#!/usr/bin/env bash
# C.H. Robinson complaint — first live slice on the local k3s dev stack.
#
#   original PDF (Vux store) --DEVELOPMENT INGRESS--> MinIO
#     -> valled schedule -> Vworker+Vextract (document-text-v1)
#     -> Vroster (receipt, catalog, relay) -> Vworker+Vprose (prose-observations-v1)
#     -> Vroster (terminal receipt) -> verified export for Vux
#
# DEVELOPMENT ONLY. Ingress here is an operator script, not VAPI's upload API
# and not Vwriter. Reuses scripts/k3s-dev.sh's backing services, secrets and
# Vworker image. Credentials stay in 0600 files under the state directory and
# in Kubernetes Secrets; nothing here prints them.
set -euo pipefail

script_dir=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
valle_root=$(cd -- "$script_dir/.." && pwd)
parent=$(dirname "$valle_root")
sact_root=${SACT_REPOSITORY_ROOT:-"$parent/sact"}
state_root=${VALLE_K3S_DEV_STATE_DIR:-"$valle_root/.local-k3s"}
state="$state_root/ch-robinson"
namespace=${VALLE_K3S_DEV_NAMESPACE:-valle-dev}
registry=${VALLE_DEV_REGISTRY:-localhost:5000}
example="$valle_root/crates/valled/examples/ch-robinson"
world_file="$example/ch-robinson.val"
patterns_file="$example/prose-patterns-v1.json"
world_id=ch-robinson-complaint
complaint_sha256=bafa91f91c16614dbf22f431f4e7c7617b334ac9205db7bfec526fda3e035f4e
vux_root=${VUX_REPOSITORY_ROOT:-"$parent/vux"}
vux_data=${VUX_USER_DATA_DIR:-"$HOME/.config/vux"}
valled="$valle_root/target/debug/valled"
vroster="$valle_root/target/debug/vroster"
valled_unit=valle-dev-valled
vroster_unit=valle-dev-vroster-ch-robinson

say() { printf '\n==> %s\n' "$*" >&2; }
die() { printf 'error: %s\n' "$*" >&2; exit 1; }
need() { command -v "$1" >/dev/null 2>&1 || die "install $1 first"; }
kc() { kubectl -n "$namespace" "$@"; }
prepare_state() { mkdir -p "$state/runs"; chmod 700 "$state_root" "$state"; }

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

build_tools() {
  say 'Building valled and vroster'
  (cd "$valle_root" && cargo build --locked -p valled -p vroster) >&2
}

ensure_registry() {
  need podman
  if ! podman container exists valle-dev-registry; then
    say "Starting the development image registry on $registry"
    podman run -d --name valle-dev-registry --restart=always \
      -p 127.0.0.1:5000:5000 -v valle-dev-registry:/var/lib/registry \
      docker.io/library/registry:2 >/dev/null
  fi
  podman start valle-dev-registry >/dev/null
}

# k3s's containerd pulls `localhost:5000/...@sha256:...` over plain HTTP, so
# no sudo/ctr import is needed. The descriptor pins the pushed manifest digest.
images() {
  ensure_registry
  say 'Building Vextract (binary + Poppler) and Vprose (spaCy) images'
  "$sact_root/scripts/build-vextract-image.sh" localhost/vextract:local >&2
  "$sact_root/scripts/build-vprose-image.sh" >&2
  local name
  for name in vextract vprose; do
    podman tag "localhost/$name:local" "$registry/sact/$name:dev"
    podman push -q --tls-verify=false --digestfile "$state/$name.digest" \
      "$registry/sact/$name:dev" >&2
    printf '%s %s\n' "$name" "$(cat "$state/$name.digest")" >&2
  done
}

upload() { # file bucket prefix extension media-type contract
  "$valled" dev-ingress upload --file "$1" \
    --expect-sha256 "$(sha256sum "$1" | cut -d' ' -f1)" \
    --bucket "$2" --prefix "$3" --extension "$4" --media-type "$5" --contract "$6"
}

assets() {
  load_infra
  say 'Uploading the pinned pattern set and configuration schemas'
  upload "$patterns_file" valle-evidence prose-patterns .json application/json \
    prose-patterns-v1 > "$state/patterns.upload.json"
  local pinned
  pinned=$(jq -r '.typed_object_ref.object.digest.hex' "$state/patterns.upload.json")
  grep -q "$pinned" "$world_file" ||
    die "the world pins a different pattern digest than $patterns_file ($pinned)"
  local name
  for name in vextract vprose; do
    upload "$sact_root/schemas/$name-0.2.0.config.schema.json" valle-components \
      "schemas/$name/0.2.0" .json application/schema+json service-config-schema \
      > "$state/$name.schema.upload.json"
  done
}

sealing() {
  load_infra
  say 'Installing runtime Secrets (worker token, descriptor keys, service identity)'
  "$script_dir/k3s-dev.sh" runtime-secrets >&2
  [[ -s "$state_root/service-recipient.txt" ]] || die 'service recipient was not generated'
  # The development resource document Valled seals per service. In-cluster
  # endpoint; credentials from infra.env. Mode 0600, never logged.
  umask 077
  jq -n --arg endpoint "http://minio.$namespace.svc.cluster.local:9000" \
    --arg access "$MINIO_ACCESS_KEY" --arg secret "$MINIO_SECRET_KEY" '
    {resource_alias: "minio-primary", resource_id: "minio-primary",
     resource: {schema_version: 1, resource_id: "minio-primary", kind: "minio",
       endpoint: $endpoint, region: "us-east-1", access_key_id: $access,
       secret_access_key: $secret, allow_http: true}} as $minio
    | {schema_version: 1, components: {"sact.vextract": [$minio], "sact.vprose": [$minio]}}' \
    > "$state/service-resources.json"
}

descriptors() {
  local vextract_digest vprose_digest
  vextract_digest=$(sed 's/^sha256://' "$state/vextract.digest")
  vprose_digest=$(sed 's/^sha256://' "$state/vprose.digest")
  jq -n --arg registry "$registry" \
    --arg vextract "$vextract_digest" --arg vprose "$vprose_digest" \
    --slurpfile vextract_schema "$state/vextract.schema.upload.json" \
    --slurpfile vprose_schema "$state/vprose.schema.upload.json" '
    def port($c; $required): {name: $c, label: $c, description: "", contract: $c,
      required: $required, multiple: false};
    def descriptor($id; $name; $digest; $exe; $args; $port; $schema; $in; $out; $text):
      {service_id: $id, version: "0.2.0",
       image: {repository: "\($registry)/sact/\($name)", digest: {algorithm: "sha256", hex: $digest}},
       startup: {executable: $exe, arguments: $args},
       http: {port: $port, liveness_path: "/health/live", readiness_path: "/health/ready"},
       configuration_schema: $schema[0].typed_object_ref.object,
       required_resources: ["minio"], accepts: [$in], emits: [$out],
       catalog: {reference: "catalog/\($name)", display_name: $name, description: $text,
         kind: "service", execution_mode: "resident", role: "extractor",
         default_pool: "documents", inputs: [port($in; true)], outputs: [port($out; false)],
         configuration: (if $name == "vextract" then [{
           name: "document_text", label: "Document text bindings",
           description: "Page-addressed PDF extraction settings.",
           kind: "object", required: false, default_value: null,
           choices: [], sensitive: false, apply_mode: "deployment"
         }] else [] end), tags: []}};
    [descriptor("sact.vextract"; "vextract"; $vextract; "/usr/local/bin/vextract"; ["serve"];
       8083; $vextract_schema; "document.pdf"; "document-text-v1";
       "Bounded PDF text-layer extraction into page-addressed canonical text. No OCR."),
     descriptor("sact.vprose"; "vprose"; $vprose; "python"; ["-m", "vprose", "serve"];
       8087; $vprose_schema; "document-text-v1"; "prose-observations-v1";
       "Source-backed mentions and context spans. Observations, not facts.")]' \
    > "$state/native-services.json"
}

daemon_env() {
  load_infra
  local recipient
  recipient=$(cat "$state_root/service-recipient.txt")
  umask 077
  {
    printf "DATABASE_URL='%s'\n" "$DATABASE_URL"
    printf "NATS_URL='%s'\n" "$NATS_URL"
    printf "MINIO_ENDPOINT='%s'\nMINIO_REGION='us-east-1'\nMINIO_ALLOW_HTTP='true'\n" "$MINIO_ENDPOINT"
    printf "MINIO_ACCESS_KEY='%s'\nMINIO_SECRET_KEY='%s'\n" "$MINIO_ACCESS_KEY" "$MINIO_SECRET_KEY"
    printf "VALLE_WORKER_IMAGE='localhost/valle/vworker:dev'\nVALLE_PLAN_BUCKET='valle-plans'\n"
    printf "VALLE_KUBERNETES_NAMESPACE='%s'\n" "$namespace"
    printf "VALLE_CONTAINER_NATS_URL='nats://nats.%s.svc.cluster.local:4222'\n" "$namespace"
    printf "VALLE_CONTAINER_MINIO_ENDPOINT='http://minio.%s.svc.cluster.local:9000'\n" "$namespace"
    printf "VALLE_MINIO_SECRET='valle-minio'\nVALLE_RUNTIME_SECRET='valle-worker-runtime'\n"
    printf "VWORKER_MINIO_READ_ROUTES='primary:valle-plans,primary:valle-components,primary:valle-evidence'\n"
    printf "VWORKER_OUTPUT_BUCKET='valle-results'\n"
    printf "VALLED_INGRESS_MODE='insecure-development-open-tcp'\n"
    printf "VALLED_ACTIVATION_TIMEOUT_SECONDS='240'\nVALLE_K3S_ROLLOUT_TIMEOUT_SECONDS='210'\n"
    printf "VALLED_NATIVE_SERVICE_DESCRIPTORS_JSON='%s'\n" "$(jq -c . "$state/native-services.json")"
    printf "VALLED_SERVICE_RESOURCES_FILE='%s'\n" "$state/service-resources.json"
    printf "VALLED_SERVICE_RECIPIENT_KEY_ID='development'\n"
    printf "VALLED_SERVICE_RECIPIENT_KEYS_JSON='%s'\n" "$(jq -cn --arg k "$recipient" '{development:$k}')"
    printf "KUBECONFIG='%s'\nPATH='%s'\nRUST_LOG='%s'\n" "${KUBECONFIG:-$HOME/.kube/config}" "$PATH" "${RUST_LOG:-info}"
  } > "$state/valled.env"
}

start_unit() { # unit envfile command...
  local unit=$1 envfile=$2; shift 2
  systemctl --user stop "$unit.service" 2>/dev/null || true
  systemctl --user reset-failed "$unit.service" 2>/dev/null || true
  systemd-run --user --unit="$unit" --collect --property=EnvironmentFile="$envfile" \
    --working-directory="$valle_root" -- "$@" >/dev/null
  sleep 2
  systemctl --user is-active --quiet "$unit.service" ||
    { journalctl --user -u "$unit" -n 30 --no-pager >&2; die "$unit did not start"; }
}

daemon() {
  daemon_env
  say "Starting Valled as user unit $valled_unit (logs: journalctl --user -u $valled_unit)"
  start_unit "$valled_unit" "$state/valled.env" "$valled" run
}

deploy() {
  load_infra
  local key id status
  key="ch-robinson-world-$(sha256sum "$world_file" "$state/native-services.json" | sha256sum | cut -c1-16)"
  say "Submitting $world_id (idempotency key $key)"
  "$valled" submit --file "$world_file" --idempotency-key "$key" --wait-seconds 300 \
    > "$state/submission.json" || true
  id=$(jq -er '.submission_id' "$state/submission.json") || die "submission failed: $(cat "$state/submission.json")"
  status=$("$valled" status --submission-id "$id" | tee "$state/submission-status.json" | jq -r '.status')
  [[ "$status" == compiled ]] ||
    die "submission $id is '$status'; see $state/submission-status.json and journalctl --user -u $valled_unit"
  say 'Waiting for both Vworker+service pods to be ready'
  kc wait --for=condition=Ready pod -l "valle.dev/world-id=$world_id" --timeout=240s >&2
}

# Each rendered service.json must satisfy the configuration schema its
# descriptor pins; the schema bytes are fetched by digest, not from the repo.
check_configs() {
  load_infra
  python3 -c 'import jsonschema' 2>/dev/null || { say 'python3-jsonschema missing; skipping schema check'; return; }
  local name ref cm
  for name in vextract vprose; do
    ref="$state/$name.schema.ref.json"
    jq ".[] | select(.service_id == \"sact.$name\") | .configuration_schema" "$state/native-services.json" > "$ref"
    rm -f "$state/$name.schema.json"
    "$valled" dev-ingress verify --reference "$ref" --save "$state/$name.schema.json" >/dev/null
    cm=$(kc get configmap -l "valle.dev/world-id=$world_id,valle.dev/runner-id=$name" -o json |
      jq -r '.items[0].data["service.json"]')
    python3 -c 'import json,sys,jsonschema; jsonschema.validate(json.loads(sys.argv[1]), json.load(open(sys.argv[2])))' \
      "$cm" "$state/$name.schema.json" || die "deployed $name configuration does not match its pinned schema"
    printf 'deployed %s configuration matches schema %s\n' "$name" "$(jq -r .digest.hex "$ref")" >&2
  done
}

roster() {
  load_infra
  say 'Exporting the active deployment pinned workflow plan (read-only)'
  "$valled" workflow-plan --world-id "$world_id" > "$state/workflow-plan.json"
  local deployment
  deployment=$(jq -er '.deployment_id' "$state/workflow-plan.json")
  # Vroster's target-inventory config is required by its CLI; serve-workflow
  # only uses batch_size, and status uses deployment_id.
  jq -n --arg deployment "$deployment" '{schema_version: 1, deployment_id: $deployment,
    namespace: "ch-robinson", batch_size: 10, poll_interval_seconds: 15,
    routes: {"unused-target-inventory": {subject: "valle.vroster.ch-robinson.targets"}}}' \
    > "$state/vroster.json"
  # Vroster keeps its own sqlx migration history, so it gets its own
  # database on the same server rather than sharing Valled's.
  kc exec postgres-0 -- psql -U valle -d valle -tAc \
    "SELECT 1 FROM pg_database WHERE datname = 'vroster'" | grep -q 1 ||
    kc exec postgres-0 -- psql -U valle -d valle -c 'CREATE DATABASE vroster' >&2
  umask 077
  printf "DATABASE_URL='%s'\nNATS_URL='%s'\nVROSTER_ALLOW_INSECURE_LOCAL='true'\nRUST_LOG='vroster=info'\n" \
    "${DATABASE_URL%/valle}/vroster" "$NATS_URL" > "$state/vroster.env"
  DATABASE_URL="${DATABASE_URL%/valle}/vroster" "$vroster" --config "$state/vroster.json" migrate >&2
  say "Starting Vroster serve-workflow as user unit $vroster_unit"
  start_unit "$vroster_unit" "$state/vroster.env" "$vroster" --config "$state/vroster.json" \
    serve-workflow --plan "$state/workflow-plan.json"
}

setup() {
  need kubectl; need jq; need systemd-run
  prepare_state
  kubectl -n "$namespace" get statefulset minio >/dev/null 2>&1 || "$script_dir/k3s-dev.sh" up
  build_tools
  images
  assets
  sealing
  descriptors
  daemon
  deploy
  check_configs
  roster
  status
}

vroster_cli() { DATABASE_URL="${DATABASE_URL%/valle}/vroster" "$vroster" --config "$state/vroster.json" "$@"; }

catalog() { # contract -> JSON array of catalog records
  vroster_cli lookup-outputs --contract "$1" --limit 100
}

save_diagnostics() { # directory reason
  local dir=$1/diagnostics
  mkdir -p "$dir"
  printf '%s\n' "$2" > "$dir/reason.txt"
  kc get pods -l "valle.dev/world-id=$world_id" -o wide > "$dir/pods.txt" 2>&1 || true
  local pod
  for pod in $(kc get pods -l "valle.dev/world-id=$world_id" -o name 2>/dev/null); do
    kc logs "$pod" --all-containers --prefix --tail=200 > "$dir/$(basename "$pod").log" 2>&1 || true
  done
  journalctl --user -u "$valled_unit" -n 300 --no-pager > "$dir/valled.log" 2>&1 || true
  journalctl --user -u "$vroster_unit" -n 300 --no-pager > "$dir/vroster.log" 2>&1 || true
  vroster_cli status > "$dir/vroster-status.json" 2>&1 || true
  printf 'diagnostics saved to %s\n' "$dir" >&2
}

run() {
  local key=${1:-ch-robinson-complaint-$complaint_sha256-v1}
  need jq
  load_infra
  [[ -f "$state/workflow-plan.json" ]] || die "run '$0 setup' first"
  local original="$vux_data/evidence/objects/$complaint_sha256"
  [[ -f "$original" ]] || die "the complaint is not in Vux's store at $original"
  local work="$state/runs/work-$key"
  mkdir -p "$work"

  say 'DEVELOPMENT INGRESS: verifying the Vux-stored original and uploading it to MinIO'
  [[ "$(sha256sum "$original" | cut -d' ' -f1)" == "$complaint_sha256" ]] ||
    die "the Vux-stored original does not have SHA-256 $complaint_sha256"
  upload "$original" valle-evidence sources .pdf application/pdf document.pdf \
    > "$work/ingress.json"
  jq -e '.verified_after_upload and .sha256 == "'"$complaint_sha256"'"' "$work/ingress.json" >/dev/null

  # Fresh ids per attempt; a replayed key returns the original dispatch.
  local stamp; stamp=$(date -u +%Y%m%dT%H%M%SZ)
  jq -n --arg world "$world_id" --arg key "$key" --arg stamp "$stamp" \
    --slurpfile ingress "$work/ingress.json" '{
      world_id: $world, system_id: "vextract",
      execution_id: "chr-exec-\($stamp)", trace_id: "chr-trace-\($stamp)",
      idempotency_key: $key, inputs: [$ingress[0].typed_object_ref]}' > "$work/work.json"
  say "Scheduling vextract with idempotency key $key"
  "$valled" schedule --file "$work/work.json" | tee "$work/schedule-$stamp.json" >&2
  local execution trace job
  execution=$(jq -r .execution_id "$work/schedule-$stamp.json")
  trace=$(jq -r .trace_id "$work/schedule-$stamp.json")
  job=$(jq -r .job_id "$work/schedule-$stamp.json")
  local dir="$state/runs/$execution"
  mkdir -p "$dir"
  cp "$work/ingress.json" "$dir/ingress.json"
  cp "$work/schedule-$stamp.json" "$dir/schedule-$stamp.json"

  say "Waiting for Vroster to record both outputs of execution $execution"
  local text prose deadline=$((SECONDS + ${CH_ROBINSON_RUN_TIMEOUT_SECONDS:-300}))
  while :; do
    text=$(catalog document-text-v1 | jq -c --arg e "$execution" '[.[] | select(.execution_id == $e)]')
    prose=$(catalog prose-observations-v1 | jq -c --arg e "$execution" '[.[] | select(.execution_id == $e)]')
    if [[ $(jq length <<< "$text") -ge 1 && $(jq length <<< "$prose") -ge 1 ]]; then break; fi
    if (( SECONDS > deadline )); then
      local stage='vextract (no document-text-v1 output recorded by Vroster)'
      [[ $(jq length <<< "$text") -ge 1 ]] && stage='vroster relay or vprose (no prose-observations-v1 output recorded)'
      save_diagnostics "$dir" "timed out at stage: $stage"
      die "pipeline did not complete; stopped at: $stage"
    fi
    sleep 3
  done
  jq -n --argjson text "$text" --argjson prose "$prose" '{document_text: $text, prose_observations: $prose}' \
    > "$dir/catalog.json"
  local text_count prose_count
  text_count=$(jq length <<< "$text"); prose_count=$(jq length <<< "$prose")
  [[ $text_count -eq 1 && $prose_count -eq 1 ]] ||
    die "execution $execution has $text_count text and $prose_count prose catalog rows (expected 1 each)"

  say 'Verifying both committed output objects against their recorded digests'
  jq '.document_text[0].object' "$dir/catalog.json" > "$dir/document-text.ref.json"
  jq '.prose_observations[0].object' "$dir/catalog.json" > "$dir/prose-observations.ref.json"
  rm -f "$dir/document-text.json" "$dir/prose-observations.json"
  "$valled" dev-ingress verify --reference "$dir/document-text.ref.json" \
    --save "$dir/document-text.json" > "$dir/document-text.verify.json"
  "$valled" dev-ingress verify --reference "$dir/prose-observations.ref.json" \
    --save "$dir/prose-observations.json" > "$dir/prose-observations.verify.json"
  local pages
  pages=$(jq '.pages | length' "$dir/document-text.json")
  [[ "$pages" == 66 ]] || die "document-text-v1 has $pages pages, expected 66"
  jq -e --arg sha "$complaint_sha256" '.source.sha256 == $sha and .extraction.page_count == 66' \
    "$dir/document-text.json" >/dev/null || die 'document text does not point at the complaint'
  jq -e '[.mentions[] | select(.type == "USDOT") | .value] | (index("4005857") != null and index("3487141") != null)' \
    "$dir/prose-observations.json" >/dev/null || die 'USDOT 4005857/3487141 mentions are missing'

  # The Vux import bundle: the verified object plus where it came from.
  jq -n --arg world "$world_id" --arg key "$key" --arg execution "$execution" \
    --arg trace "$trace" --arg job "$job" --arg sha "$complaint_sha256" \
    --slurpfile catalog "$dir/catalog.json" --slurpfile plan "$state/workflow-plan.json" \
    --slurpfile ingress "$dir/ingress.json" '{
      schema_version: 1, kind: "valle-run-v1",
      ingress: "development-operator-ingress", world_id: $world,
      deployment_id: $plan[0].deployment_id, execution_id: $execution, trace_id: $trace,
      idempotency_key: $key, initial_job_id: $job,
      source: {sha256: $sha, object: $ingress[0].typed_object_ref.object},
      outputs: {document_text: $catalog[0].document_text[0],
                prose_observations: $catalog[0].prose_observations[0]},
      exported_at: (now | todate)}' > "$dir/run.json"
  status_run "$dir"
  # Vux re-verifies the observation bytes against the catalog digest before
  # keeping them; re-importing the same run is a no-op.
  if [[ -f "$vux_root/desktop/valle-runs.cjs" && -d "$vux_data/evidence" ]] && command -v node >/dev/null; then
    node -e "require(process.argv[1]).importRun(process.argv[2], process.argv[3])
      .then((r) => console.log('imported into Vux: ' + r.id))" \
      "$vux_root/desktop/valle-runs.cjs" "$vux_data" "$dir/run.json" ||
      die "Vux refused the run export; see $dir"
    printf 'Open Vux, then the complaint document tab: VALLE RUN · OBSERVATIONS\n'
  else
    printf '\nVux import file: %s\n' "$dir/run.json"
  fi
}

status_run() {
  local dir=$1
  jq -r '"deployment:     \(.deployment_id)
execution:      \(.execution_id)
trace:          \(.trace_id)
initial job:    \(.initial_job_id)
text output:    \(.outputs.document_text.object.digest.algorithm):\(.outputs.document_text.object.digest.hex)  job \(.outputs.document_text.source_job_id)
prose output:   \(.outputs.prose_observations.object.digest.algorithm):\(.outputs.prose_observations.object.digest.hex)  job \(.outputs.prose_observations.source_job_id)"' \
    "$dir/run.json"
}

status() {
  load_infra
  kc get pods -l "valle.dev/world-id=$world_id" -o wide || true
  [[ -f "$state/workflow-plan.json" ]] &&
    printf 'deployment: %s\n' "$(jq -r .deployment_id "$state/workflow-plan.json")"
  [[ -f "$state/vroster.json" ]] && vroster_cli status | jq -c .workflow
  local run
  for run in "$state"/runs/chr-exec-*/run.json; do
    [[ -f "$run" ]] || continue
    printf '\n'; status_run "$(dirname "$run")"
  done
}

down() {
  systemctl --user stop "$vroster_unit.service" "$valled_unit.service" 2>/dev/null || true
  say 'Stopped Vroster and Valled units; deployments, pods and data were left intact'
}

usage() {
  cat <<'HELP'
Usage: scripts/ch-robinson-dev.sh COMMAND   (DEVELOPMENT ONLY)
  setup         Build/push images, upload pinned assets, seal resources, start
                Valled, deploy the world, start Vroster on the exported plan
  run [KEY]     Development ingress of the Vux-stored complaint, schedule,
                wait, verify outputs; prints deployment/execution/trace/output IDs
  status        Pods, Vroster workflow counts, and every recorded run
  down          Stop the Valled and Vroster user units (keep data)
HELP
}

case ${1:-} in
  setup) setup ;;
  run) shift; run "$@" ;;
  status) status ;;
  down) down ;;
  images) prepare_state; images ;;
  daemon) prepare_state; descriptors; daemon ;;
  roster) roster ;;
  check-configs) check_configs ;;
  *) usage; [[ $# -eq 0 || ${1:-} == help ]] || exit 2 ;;
esac
