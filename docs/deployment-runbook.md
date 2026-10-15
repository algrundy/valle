# Valle deployment runbook

> Historical Docker runbook: the current daemon uses k3s. For the current deployed control plane and pipeline proof, use [Deployed k3s pipeline](k3s-pipeline.md).

This is the operator-facing procedure for the current local Docker deployment
path. It covers preparing the development stack, publishing a component,
starting Valled, deploying Valang directly or through Vux, submitting work,
observing staged replacement, diagnosing failures, and undeploying safely.

For design rationale and state-machine details, see
[Valle deployment lifecycle](deployment-lifecycle.md).

The commands use the repository's development credentials and open local
ingress. They are for a development machine only.

## JetStream subject shape

The current runner planner generates subjects with this shape:

```text
valle.deployments.<deployment-id>.runners.<runner-id>.runs
valle.deployments.<deployment-id>.runners.<runner-id>.commands
valle.deployments.<deployment-id>.runners.<runner-id>.runs.dead
```

The Docker actuator and Compose initializer use matching wildcard subjects:

```text
VALLE_RUNS:    valle.deployments.*.runners.*.runs
VALLE_COMMANDS: valle.deployments.*.runners.*.commands
VALLE_RUN_DLQ: valle.deployments.*.runners.*.runs.dead
VALLE_AUDIT_V3: valle.audit.>
```

Valled reconciles an existing stream to this compiled configuration, so a
previous local stream using the shorter legacy shape is updated on startup.

After the source is corrected and Valled is rebuilt, confirm the live stream
configuration:

```bash
nats --server nats://127.0.0.1:4222 stream info VALLE_RUNS --json \
  | jq '.config.subjects, .config.retention'

nats --server nats://127.0.0.1:4222 stream info VALLE_COMMANDS --json \
  | jq '.config.subjects, .config.retention'

nats --server nats://127.0.0.1:4222 stream info VALLE_RUN_DLQ --json \
  | jq '.config.subjects, .config.retention'
```

Do not continue with a staged Docker deployment if the live subjects do not
match the generated form above.

## What this runbook operates

The local stack is:

```text
Vux -> VAPI -> PostgreSQL submission inbox -> Valled
                                                |
                           +--------------------+--------------------+
                           |                    |                    |
                        MinIO              NATS JetStream          Docker
                     plans/artifacts        work/status        Vworker instances
```

VGate is not currently in Valled's deployment or scheduling read path. Vactl
may publish a release to VGate, but Valled still needs the same release JSON
registered in its PostgreSQL release table.

## Prerequisites

Required locally:

- Docker with the Compose plugin.
- A user account allowed to access the Docker socket.
- Rust/Cargo matching the workspace toolchain.
- `jq`, `curl`, `tar`, and the NATS CLI.
- `wasm-tools`.
- The `wasm32-unknown-unknown` Rust target.
- Valle and Vact checked out as sibling repositories.

Expected layout:

```text
/home/smackman/flatfoot-intelligence/
    valle/
    vact/
```

Verify the tools and target:

```bash
docker info
docker compose version
cargo --version
jq --version
nats --version
wasm-tools --version
rustup target list --installed | grep -x wasm32-unknown-unknown
```

If the target is missing:

```bash
rustup target add wasm32-unknown-unknown
```

Valled invokes Docker directly. If `docker info` fails for the current user,
fix Docker access before starting Valled. Starting the daemon under `sudo`
often loses the carefully prepared environment and creates root-owned local
state.

## Local names and ports

| Service | Local address |
|---|---|
| PostgreSQL | `127.0.0.1:5432` |
| NATS client | `127.0.0.1:4222` |
| NATS monitor | `http://127.0.0.1:8222` |
| MinIO API | `http://127.0.0.1:9000` |
| MinIO console | `http://127.0.0.1:9001` |
| VAPI | `http://127.0.0.1:50051` |
| Vux | `http://127.0.0.1:5173` |

The Compose project creates the Docker network `valle_default` when invoked
from the Valle repository with the default project name.

## 1. Start infrastructure

From the Valle repository:

```bash
cd /home/smackman/flatfoot-intelligence/valle
docker compose up -d postgres nats minio
docker compose run --rm minio-init
```

Wait for all three services:

```bash
docker compose ps
curl -fsS http://127.0.0.1:8222/healthz
curl -fsS http://127.0.0.1:9000/minio/health/live
docker compose exec -T postgres pg_isready -U valle -d valle
```

The MinIO initializer creates:

- `valle-components`
- `valle-plans`
- `valle-evidence`
- `valle-results`

## 2. Generate local signing material and publish the demo component

The existing setup script prepares the CSV demonstration artifacts. It:

- Generates a local Ed25519 signing key when one does not exist.
- Builds the Vact CSV-to-JSON component.
- Wraps it as a WebAssembly component.
- Publishes the WASM, WIT contract, and signed descriptor to MinIO.
- Writes the release document to `.local-demo/release.json`.
- Uploads the example CSV input to `valle-evidence`.

Run:

```bash
cd /home/smackman/flatfoot-intelligence/valle
./scripts/local-vworker-demo.sh setup
```

The script also creates topology for the older hand-built worker demo. That
topology is not authoritative for Valled deployments; the Docker actuator owns
the deployment-scoped topology described at the beginning of this runbook.

Inspect the generated release without printing the private signing key:

```bash
jq '{
  component_id,
  version,
  signing_key_id: .descriptor_ref.signing_key_id,
  descriptor_digest: .descriptor_ref.object.digest.hex,
  wasm_digest: .descriptor.artifact.digest.hex,
  wit_digest: .descriptor.wit_contract.digest.hex
}' .local-demo/release.json
```

The private key lives in `.local-demo/signing.env`. Do not commit that file or
paste its contents into logs.

## 3. Build the Vworker image

Vworker currently depends on Vact's sibling `vact-host-bindings` crate. Build
from the common parent with a curated archive so unrelated repositories,
credentials, Git data, and target directories do not enter the Docker context:

```bash
cd /home/smackman/flatfoot-intelligence
tar -cf - \
  valle/Cargo.toml valle/Cargo.lock valle/crates \
  vact/Cargo.toml vact/Cargo.lock vact/crates \
  vact/functions/csv-to-json vact/tools/vactl vact/wit \
  | docker build \
      --file valle/crates/vworker/Dockerfile \
      --tag valle/vworker:dev \
      -
```

Verify the image and its non-root runtime user:

```bash
docker run --rm valle/vworker:dev --help
docker image inspect valle/vworker:dev --format '{{.Config.User}}'
docker run --rm --entrypoint /usr/bin/id valle/vworker:dev
```

Expected image user: `10001:10001`.

## 4. Build Valled and register the release

```bash
cd /home/smackman/flatfoot-intelligence/valle
cargo build --locked -p valled
```

Register and activate the release in Valled's PostgreSQL registry:

```bash
export DATABASE_URL=postgres://valle:valle@127.0.0.1:5432/valle

target/debug/valled release register \
  --file .local-demo/release.json \
  --activate
```

This step is required even if Vactl also sent the release to VGate. Valled does
not yet consume VGate's release store.

## 5. Start Valled

Use a dedicated terminal. Load the generated public descriptor key and set the
host and container endpoints separately:

```bash
cd /home/smackman/flatfoot-intelligence/valle
. .local-demo/signing.env

export DATABASE_URL=postgres://valle:valle@127.0.0.1:5432/valle
export NATS_URL=nats://127.0.0.1:4222

export MINIO_ENDPOINT=http://127.0.0.1:9000
export MINIO_REGION=us-east-1
export MINIO_ACCESS_KEY=minioadmin
export MINIO_SECRET_KEY=minioadmin
export MINIO_ALLOW_HTTP=true

export VALLE_WORKER_IMAGE=valle/vworker:dev
export VALLE_RUNTIME=docker
export VALLE_DOCKER_NETWORK=valle_default
export VALLE_CONTAINER_NATS_URL=nats://nats:4222
export VALLE_CONTAINER_MINIO_ENDPOINT=http://minio:9000

export VWORKER_DESCRIPTOR_KEYS_JSON="{\"development\":\"$VWORKER_DESCRIPTOR_PUBLIC_KEY\"}"
export VWORKER_MINIO_READ_ROUTES=primary:valle-plans,primary:valle-components,primary:valle-evidence
export VWORKER_OUTPUT_STORE=primary
export VWORKER_OUTPUT_BUCKET=valle-results

export VALLED_INGRESS_MODE=insecure-development-open-tcp
export RUST_LOG=valled=debug,info

target/debug/valled run
```

Valled applies PostgreSQL migrations at startup and creates the runtime-event
JetStream topology before starting any Vworker.

Useful optional settings:

| Variable | Default | Meaning |
|---|---:|---|
| `VALLED_POLL_MS` | `5000` | Submission notification recovery interval. |
| `VALLED_RECONCILIATION_INTERVAL_SECONDS` | `30` | Automatic drain and runtime reconciliation interval; `0` disables it. |
| `VALLED_CLAIM_BATCH` | `32` | Submission claim batch size. |
| `VALLED_ACTIVATION_TIMEOUT_SECONDS` | `60` | Overall candidate activation deadline. |
| `VALLE_DOCKER_HEALTH_TIMEOUT_SECONDS` | `90` | Per-runner Docker/Vworker health wait. |
| `VALLE_DOCKER_HEALTH_POLL_MS` | `1000` | Docker health polling interval. |
| `VALLED_RUNTIME_HEARTBEAT_TIMEOUT_SECONDS` | `100` | Silence deadline for runtime observations. |
| `VALLE_STREAM_MAX_AGE_SECONDS` | `86400` | Work/result/dead-letter stream maximum age. |

The overall activation timeout is currently shorter than the Docker health
timeout by default. Because Docker actuation waits synchronously, a candidate
may spend up to the Docker timeout starting and then be rejected for exceeding
the shorter activation deadline. For predictable local operation, set the
activation timeout at least as high as the Docker health timeout:

```bash
export VALLED_ACTIVATION_TIMEOUT_SECONDS=120
export VALLE_DOCKER_HEALTH_TIMEOUT_SECONDS=90
```

Set those before starting the daemon.

## 6A. Deploy Valang directly

In another terminal:

```bash
cd /home/smackman/flatfoot-intelligence/valle
export DATABASE_URL=postgres://valle:valle@127.0.0.1:5432/valle

target/debug/valled submit \
  --file crates/valled/examples/local-csv.val \
  --idempotency-key "local-csv-$(date +%s)" \
  --wait-seconds 120
```

The command prints a submission UUID. Keep it for status inspection.

Expected lifecycle:

```text
pending -> compiling -> deploying -> compiled
```

`compiled` means the Docker candidate was reported healthy and promoted. It
does not mean a unit of work has run.

If the command times out, it does not cancel the submission. Inspect the same
submission ID rather than submitting a duplicate immediately.

## 6B. Deploy through Vux

VAPI and Vux are optional if deploying Valang directly. To exercise the full
authoring path, start VAPI in another terminal:

```bash
cd /home/smackman/flatfoot-intelligence/valle
export VAPI_DATABASE_URL=postgres://valle:valle@127.0.0.1:5432/valle
cargo run --locked -p vapi
```

Then start Vux:

```bash
cd /home/smackman/flatfoot-intelligence/vux
npm run dev -- --host 127.0.0.1
```

Open `http://127.0.0.1:5173/build/my-pilot`, validate the drawing, and deploy
the validated digest. Vux polls the same durable submission state used by the
CLI.

VAPI currently serves a compiled static catalog and Vux has a development
fallback. The catalog is not yet filtered by VGate policy or principal.

## 7. Observe a deployment

### Submission status

```bash
target/debug/valled status \
  --submission-id <submission-uuid> \
  | jq
```

The public status currently shows deployment revision, runtime status, runner
status, plan location, plan digest, and errors. It does not yet show
`desired_state` or `activation_state`.

### Authoritative PostgreSQL state

```bash
docker compose exec -T postgres psql -U valle -d valle -c "
SELECT id,
       system_id AS world_id,
       revision,
       desired_state,
       activation_state,
       status,
       rollback_of,
       runtime_error,
       created_at,
       stopped_at
FROM system_deployments
ORDER BY system_id, revision;
"
```

Confirm which deployment owns scheduling authority:

```bash
docker compose exec -T postgres psql -U valle -d valle -c "
SELECT world_id, system_id, deployment_id, plan_digest, activated_at
FROM active_ecs_system_plans
ORDER BY world_id, system_id;
"
```

For an operational active deployment, the deployment should be
`running/active/healthy`, and its UUID should own the world's active plan rows.

### Containers

```bash
docker ps --filter label=valle.dev/managed-by=valled \
  --format 'table {{.Names}}\t{{.Status}}\t{{.Image}}'
```

Inspect ownership labels:

```bash
docker inspect <container-name> \
  | jq '.[0].Config.Labels, .[0].State.Health'
```

Read worker logs:

```bash
docker logs --tail 100 <container-name>
```

### JetStream

```bash
nats --server nats://127.0.0.1:4222 stream info VALLE_RUNS
nats --server nats://127.0.0.1:4222 consumer list VALLE_RUNS
nats --server nats://127.0.0.1:4222 consumer info VALLE_RUNS <consumer-name>
```

During a replacement, the old and new durable consumers should have different
deployment UUIDs even when their runner IDs are identical.

### MinIO plans and results

```bash
docker compose run --rm --entrypoint /bin/sh minio-init -ec '
  mc alias set local http://minio:9000 minioadmin minioadmin >/dev/null
  mc ls --recursive local/valle-plans
  mc ls --recursive local/valle-results
'
```

## 8. Submit one unit of work

The example input object was uploaded during setup. Schedule it directly:

```bash
cd /home/smackman/flatfoot-intelligence/valle
export DATABASE_URL=postgres://valle:valle@127.0.0.1:5432/valle

target/debug/valled schedule \
  --file crates/valled/examples/local-csv-work.json
```

The output identifies the dispatch ID, exact active deployment subject,
world, binding, and job ID. The PostgreSQL outbox relay publishes the work
asynchronously, so successful scheduling means durable admission, not completed
execution.

For the demonstration, use the stronger acceptance command:

```bash
export NATS_URL=nats://127.0.0.1:4222

target/debug/valled acceptance \
  --work-file crates/valled/examples/local-csv-work.json \
  --timeout-seconds 60
```

A passing report verifies:

- The deployment and runners are healthy.
- A matching result envelope arrived.
- Job, execution, trace, runner, and binding identity match.
- The expected output contract and record count match.
- The MinIO result bytes match their BLAKE3 digest.
- No matching dead letter appeared.

The example work document uses a fixed idempotency key, but job-level
idempotency is not yet enforced by Valled's `jobs` table or scheduling method.
Every `valled schedule` call currently creates a new dispatch UUID even when
that key is reused. Do not retry blindly after an ambiguous scheduling result;
inspect the jobs/outbox first. Database-enforced job idempotency remains work to
do.

## 9. Deploy a replacement revision

Modify or select another valid Valang source for the same world and submit it
with a new idempotency key:

```bash
target/debug/valled submit \
  --file <replacement.val> \
  --idempotency-key "replacement-$(date +%s)" \
  --wait-seconds 120
```

Observe PostgreSQL and Docker while the replacement starts. Expected sequence:

```text
old: running / active   / healthy
new: running / candidate / planned|starting

old: running / active   / healthy
new: running / candidate / healthy

old: running / draining / healthy
new: running / active   / healthy

old: stopped / inactive / stopped
new: running / active   / healthy
```

Promotion across all worlds in the submission occurs in one PostgreSQL
transaction. A failed candidate should become `stopped/inactive/failed`, and
the old active revision should remain unchanged.

The drain pass waits for the old consumer's `num_pending` and
`num_ack_pending` values to become zero before cleanup.

## 10. Undeploy safely

Undeploy an entire world:

```bash
target/debug/valled undeploy --world-id valled-demo
```

Or target one exact deployment revision:

```bash
target/debug/valled undeploy --deployment-id <deployment-uuid>
```

Do not specify both. Valled first records stop intent in PostgreSQL, then
removes only resources labeled for the selected deployment. The JSON report
lists removed containers and consumers.

Run the same command again if cleanup previously failed. Missing containers or
consumers are treated idempotently.

Undeploy is not rollback: it stops a deployment and removes scheduling
authority. There is currently no `valled rollback` command and no Vux Undo
operation.

## 11. Reconcile runtime drift

Normal runtime health arrives through NATS events. In addition, Valled runs an
automatic runtime-controller pass every 30 seconds by default and immediately
after daemon startup. It advances draining revisions, compares PostgreSQL
desired state with Docker, and replaces only missing, unhealthy, or
wrong-plan replicas. Healthy sibling replicas remain running.

Set a different interval before starting Valled when needed:

```bash
export VALLED_RECONCILIATION_INTERVAL_SECONDS=30
```

A value of `0` disables automatic reconciliation. That is intended for
isolated tests and deliberate maintenance, not ordinary operation.

The `reconcile` command remains an explicit way to force an immediate pass.

Reconcile one world:

```bash
target/debug/valled reconcile --world-id valled-demo
```

Reconcile one deployment:

```bash
target/debug/valled reconcile --deployment-id <deployment-uuid>
```

Run unscoped reconciliation only when you intentionally want to inspect and
repair every non-stopped deployment:

```bash
target/debug/valled reconcile
```

Review the JSON report carefully. Reconciliation can remove unexpected or
orphaned managed containers and replace failed replicas from the immutable
stored plan.

## Failure diagnosis

### Submission stays `pending`

Check that Valled is running and connected to the same PostgreSQL database:

```bash
docker compose logs --tail 100 postgres
docker compose exec -T postgres psql -U valle -d valle -c "
SELECT id, status, attempts, claimed_by, claimed_until, diagnostics
FROM virlang_submissions
ORDER BY created_at DESC
LIMIT 10;
"
```

### Submission stays `deploying`

Inspect the candidate and worker rows:

```bash
docker compose exec -T postgres psql -U valle -d valle -c "
SELECT d.id, d.system_id, d.revision, d.desired_state,
       d.activation_state, d.status, d.runtime_error,
       w.worker_id, w.status AS worker_status, w.last_error
FROM system_deployments d
LEFT JOIN deployment_workers w ON w.deployment_id = d.id
WHERE d.activation_state = 'candidate'
ORDER BY d.created_at, w.worker_id;
"
```

Then inspect the matching deployment-labeled containers and their logs.

Important current limitation: expired `deploying` submissions are not reclaimed
by the normal submission claim query. After a Valled crash during activation, a
candidate can remain stranded and block a new candidate for that world. Do not
delete it manually. Preserve the rows and diagnose them; a deterministic resume
or abort recovery command still needs to be implemented.

### Consumer creation reports no matching stream

Compare the candidate input subject with the live stream subjects:

```bash
docker compose exec -T postgres psql -U valle -d valle -Atc "
SELECT input_subject
FROM deployment_workers
ORDER BY created_at DESC
LIMIT 5;
"

nats --server nats://127.0.0.1:4222 stream info VALLE_RUNS --json \
  | jq '.config.subjects'
```

If the input contains `.runners.<runner>.runs` but the stream is configured as
`valle.deployments.*.runs`, correct the source wildcard as described at the top
of this runbook and rebuild/restart Valled.

### Consumer reports “filtered consumer not unique”

Confirm the consumer and filter include the deployment UUID:

```bash
nats --server nats://127.0.0.1:4222 consumer list VALLE_RUNS
nats --server nats://127.0.0.1:4222 consumer info VALLE_RUNS <consumer-name>
```

New planned deployments should use `vworker-<deployment-uuid>-<runner>` and a
deployment-scoped filter. A world-only consumer name indicates an old plan or
manually created topology.

### Worker image is missing

```bash
docker image inspect valle/vworker:dev
```

Rebuild it using step 3. Valled deliberately does not pull the development
image implicitly.

### Worker cannot load its plan

From the deployment worker row, collect `plan_bucket`, `plan_key`, and
`plan_digest`. Confirm the object exists:

```bash
docker compose run --rm --entrypoint /bin/sh minio-init -ec '
  mc alias set local http://minio:9000 minioadmin minioadmin >/dev/null
  mc stat local/valle-plans/<plan-key>
'
```

Also confirm the container received `http://minio:9000`, not the host-only
`127.0.0.1` endpoint.

### Descriptor key error

An error such as `invalid descriptor key` means the value in
`VWORKER_DESCRIPTOR_KEYS_JSON` is not a base64-encoded 32-byte Ed25519 public
key. The key ID is the JSON property name; the public key is the value:

```bash
. .local-demo/signing.env
export VWORKER_DESCRIPTOR_KEYS_JSON="{\"development\":\"$VWORKER_DESCRIPTOR_PUBLIC_KEY\"}"
```

Do not put the literal word `development` in the value position, and do not
give Vworker the private Vact signing key.

### Release cannot be resolved

List Valled's releases:

```bash
docker compose exec -T postgres psql -U valle -d valle -c "
SELECT component_id, version, abi, active
FROM component_releases
ORDER BY component_id, version;
"
```

Register and activate `.local-demo/release.json` again if needed. VGate's
SQLite record does not currently satisfy this lookup.

### Worker is healthy but no result arrives

Check, in order:

1. The schedule command returned the active deployment's `.runs` subject.
2. The outbox row reached `published_at`.
3. The consumer's pending and delivery counters changed.
4. Worker logs show the job ID.
5. The result stream covers the matching `.commands` subject.
6. The dead-letter stream has no matching failure.
7. The output object exists in `valle-results`.

Inspect the outbox:

```bash
docker compose exec -T postgres psql -U valle -d valle -c "
SELECT id, subject, attempts, published_at, last_error
FROM dispatch_outbox
ORDER BY created_at DESC
LIMIT 20;
"
```

### Deployment remains `draining`

Find its consumers from `deployment_workers`, then inspect each one:

```bash
nats --server nats://127.0.0.1:4222 consumer info VALLE_RUNS <consumer-name> --json \
  | jq '{num_pending, num_ack_pending, num_redelivered}'
```

Valled currently has no drain deadline or force-drain command. Preserve the
consumer and diagnose the pending job rather than deleting it manually.

### Runtime status becomes failed after silence

Check worker logs and the container state. The runtime deadline monitor marks
an observation failed when no heartbeat arrives before
`VALLED_RUNTIME_HEARTBEAT_TIMEOUT_SECONDS`. A late heartbeat from a stopped
deployment cannot reactivate it.

## Restart behavior

Infrastructure may be restarted normally because PostgreSQL, NATS, and MinIO
use named volumes:

```bash
docker compose restart postgres nats minio
```

Restart Valled with the same environment. On startup it:

- Applies migrations.
- Ensures runtime-event topology.
- Rehydrates heartbeat deadlines from active observations.
- Resumes polling pending/expired-compiling submissions.
- Continues drain checks on subsequent daemon wakes.

It does not currently recover expired submissions already marked `deploying`.
Inspect for stranded candidates after an unclean Valled shutdown.

## Safe shutdown and cleanup

Stop Valled with `Ctrl-C` so its runtime-event projection task can finish any
in-flight database write. Worker containers use `unless-stopped` and continue
running until Valled explicitly undeploys them or Docker stops them.

Prefer `valled undeploy` over raw `docker rm`, because undeploy records intent,
removes the correct JetStream consumers, and updates PostgreSQL.

To stop only the infrastructure containers while preserving their volumes:

```bash
docker compose stop postgres nats minio
```

`docker compose down --volumes` destroys the development PostgreSQL, NATS, and
MinIO volumes. Use it only when intentionally discarding all local deployment,
message, artifact, and result state.

## Rollback and Undo status

Do not attempt rollback by changing `activation_state`, `desired_state`, or
`active_ecs_system_plans` manually. Historical deployment identity and plan
fields are protected by an immutability trigger, and old deployment subjects
may have already been removed.

The eventual rollback operation must:

1. Select a historical revision.
2. Reauthorize its component releases under current policy.
3. Issue a new deployment UUID and deployment-scoped topology.
4. Recompute and publish runner plans.
5. Insert a new candidate revision with `rollback_of` set.
6. Use the ordinary health, promotion, drain, and abort path.

The current checkout has the revision and `rollback_of` schema foundation but
does not have a rollback command, backend operation, or Vux Undo control.

## Operator checklists

### Before deployment

- Infrastructure is healthy.
- JetStream stream wildcards match deployment-scoped runner subjects.
- MinIO buckets exist.
- The Vworker image exists locally and runs as a non-root user.
- The descriptor public key is loaded into Valled.
- The release is registered and active in Valled PostgreSQL.
- Valled can access Docker and the `valle_default` network.
- Host endpoints use `127.0.0.1`; container endpoints use Compose service
  names.

### Successful deployment

- Submission reaches `compiled`.
- Exactly one revision per world is `active`.
- Active revision is `running/active/healthy`.
- Active system plans point to that deployment UUID.
- Expected containers have matching deployment, runner, replica, and plan
  digest labels.
- Expected JetStream consumers exist with deployment-scoped filters.
- Previous active revision either drains or reaches `stopped/inactive`.

### Successful unit of work

- Schedule returns a deployment-scoped subject.
- Dispatch outbox row is published.
- Worker receives and authorizes the job.
- Result envelope arrives on the matching commands subject.
- Result object exists in `valle-results` and matches its digest.
- Input is acknowledged.
- No matching dead letter exists.

### Successful undeploy

- No active system plans remain for the undeployed world.
- Selected revisions are `stopped/inactive/stopped`.
- Deployment-labeled containers are gone.
- Deployment-specific consumers are gone.
- Unrelated worlds and revisions remain untouched.
