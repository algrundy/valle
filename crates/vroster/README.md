# Vroster

Vroster is Valle's target inventory and batch scheduler. It belongs beside
Vdupe and Vworker because it is shared runtime infrastructure. The same binary
serves different investigations through separate configurations; each running
instance owns one namespace and any number of configured routes. Worlds without
target polling do not need it. Sact target services execute work; Valled
activates a world but does not own the target list or polling loop.

PostgreSQL holds targets, due times, and a durable outbox. Each poll claims up
to `batch_size` due targets per route with `FOR UPDATE SKIP LOCKED`. Target state
and outbox jobs commit together. The relay publishes a batch to an exact
operator-configured JetStream subject and marks rows published only after its
persistence ACK. A target with an unpublished job cannot be claimed again.
The same job IDs can be replayed after a crash between broker ACK and database
commit; consumers must dedupe by `job_id`.

Recurring targets become due a fixed number of seconds after claim. One-shot
targets have no next due time. This intentionally uses a database poll instead
of a cron expression or an in-container timer per target. `batch_size` and
`poll_interval_seconds` bound its dispatch rate. The JSON `payload` is
target-specific, but never selects a broker subject or credential.

The published `TargetBatch` is a producer envelope:

```json
{
  "schema_version": 1,
  "namespace": "yeezy-investigation",
  "route_id": "solana-discovery",
  "jobs": [{
    "schema_version": 1,
    "job_id": "...",
    "deployment_id": "...",
    "target_id": "...",
    "generation": 1,
    "route_id": "solana-discovery",
    "target_key": "<wallet-address>",
    "payload": {"address": "<wallet-address>", "limit": 1000},
    "scheduled_at": "..."
  }]
}
```

It is not yet a Valle `WorkEnvelope` or Vdupe `FetchBatch`. A downstream
adapter must translate each job to its route's contract. The Solana adapter
must send individual finalized transaction fetches through Vdupe; Vroster's
address-level scheduling does not dedupe transactions shared by wallets.

## Try it locally

The example configuration pins one route. Supply a PostgreSQL URL through
`DATABASE_URL`, a broker URL through `NATS_URL`, and authentication through
`NATS_TOKEN_FILE` or `NATS_CREDENTIALS_FILE`. For an unauthenticated loopback
broker only, set `VROSTER_ALLOW_INSECURE_LOCAL=1`. These values stay outside
the config and target documents. Start PostgreSQL and NATS JetStream first.

From the Valle root:

```sh
cargo run -p vroster -- check
cargo run -p vroster -- migrate
cargo run -p vroster -- init-streams
cargo run -p vroster -- upsert crates/vroster/examples/target.json
cargo run -p vroster -- poll-once
cargo run -p vroster -- status
cargo run -p vroster -- serve
```

`init-streams` is a development helper. Normal service startup verifies the
existing file-backed streams and never provisions them. `serve` polls until
SIGTERM or Ctrl-C; failed polls retry at the next interval. Multiple replicas
can safely claim disjoint due rows, but rolling deployments need an
active-revision fence before old and new route configurations overlap.

The next integration is a route consumer that produces the actual worker or
Vdupe envelope, followed by cursor updates from completed captures.

## Workflow routing scaffold

A routed `Job` now carries a deployment-pinned `WorkflowPlan` and an append-only
completion trail. Vworker copies that state and the execution context into its
`ResultEnvelope` after the output object is durable. Vroster's `plan_result`
matches the result's binding and output contract to the pinned plan, builds one
deterministic `WorkEnvelope` per matching route and output, and gives each
fan-out branch its own trail. An incoming map cannot add a destination: Vroster
compares it to the active pinned plan before planning anything. Hop limits bound
cycles. Existing jobs/results without workflow state remain readable.

Migration `0002_workflow.sql` adds a result receipt and a separate workflow
outbox. `record_workflow_result` stores the reference-only result and every
next job in one PostgreSQL transaction; `relay_workflow` publishes with stable
message IDs and marks rows sent only after JetStream acknowledges persistence.
The receipt fences a conflicting replay of the same source job.
`vroster status` shows received results and pending/published workflow jobs.

For a dry run with the included fixtures:

```sh
cargo run -p vroster -- plan-result \
  crates/vroster/examples/workflow-plan.json \
  crates/vroster/examples/workflow-result.json
```

This prints the next work envelope and its completed trail without PostgreSQL
or NATS. The fixture uses dummy object references and does not invoke Vner.
With real, matching JSON files, `queue-result PLAN.json RESULT.json` commits
and relays with configured PostgreSQL and NATS; `relay-workflow PLAN.json`
retries pending rows. These commands are a manual vertical slice, not a live
result subscription.

## Automatic Result Routing

Valled pins an immutable `WorkflowPlan` compiled from world manifests and resolved release
artifacts. A routed initial `Job` carries this plan and an empty trail. When a worker
completes execution and stores its output, it publishes a `ResultEnvelope` to its runner's
command subject (`valle.deployments.<dep>.runners.<runner>.commands`).

Vroster subscribes automatically via durable pull consumers (`vroster-<dep>-<runner>`) on
`VALLE_COMMANDS`:

1. **Validation & Bounding**: Messages are bounded to 900 KiB and concurrency is limited to 16.
   Results are validated against the pinned `WorkflowPlan`: deployment ID, world, source runner,
   execution context, and emitted output contracts.
2. **Durable Dead-Lettering**: Malformed results (oversized, invalid JSON, unrouted contracts,
   or tampered execution context) are published to the dead-letter subject
   (`valle.deployments.<dep>.runners.<runner>.commands.dead` on `VALLE_RUN_DLQ`) before acknowledgement.
3. **Atomic Postgres Commit**: Valid results atomically insert a receipt (`vroster_workflow_receipts`),
   catalog each committed output in `vroster_output_catalog`, and stage next `WorkEnvelope`s in
   `vroster_workflow_outbox`.
4. **PostgreSQL-First ACK**: JetStream messages are acknowledged **only after** the PostgreSQL transaction commits.
   Transient database errors NAK the message for retry.
5. **Continuous Outbox Relay**: Vroster continuously relays pending outbox rows to the target runner's `.runs`
   subject with deterministic deduplication message IDs, marking rows published once JetStream confirms persistence.
6. **Output Catalog**: Committed outputs are indexed by contract, scope (public vs private/tenant),
   world, and execution/trace identity for authorization-filtered retrieval by downstream consumers.

### Live Demonstration

Ensure PostgreSQL and NATS JetStream are running with `DATABASE_URL` and `NATS_URL` configured.

1. **Run Migrations**:
   ```sh
   cargo run -p vroster -- migrate
   ```

2. **Start Vroster Workflow Engine**:
   To run Vroster serving both target polling and automatic workflow routing:
   ```sh
   cargo run -p vroster -- serve --workflow-plan crates/vroster/examples/workflow-plan.json
   ```
   Or to run the dedicated workflow engine alone:
   ```sh
   cargo run -p vroster -- serve-workflow --plan crates/vroster/examples/workflow-plan.json
   ```
   This binds durable pull consumers for each source runner in the plan on `VALLE_COMMANDS`
   and starts the background relay loop.

3. **Check Status**:
   ```sh
   cargo run -p vroster -- status
   ```
   Shows:
   - Due targets and pending targets outbox
   - Workflow receipts count
   - Pending vs published workflow outbox jobs
   - Total catalog outputs recorded

4. **Query Committed Outputs**:
   Lookup committed outputs by contract and tenant scope:
   ```sh
   cargo run -p vroster -- lookup-outputs --contract document.text --limit 10
   cargo run -p vroster -- lookup-outputs --contract document.text --tenant-id acme-corp --limit 10
   ```

5. **Diagnostic Commands**:
   - Dry-run result routing against fixtures (without DB or NATS):
     ```sh
     cargo run -p vroster -- plan-result \
       crates/vroster/examples/workflow-plan.json \
       crates/vroster/examples/workflow-result.json
     ```
   - Manual single-step queueing (for testing or recovery):
     ```sh
     cargo run -p vroster -- queue-result \
       crates/vroster/examples/workflow-plan.json \
       crates/vroster/examples/workflow-result.json
     ```
   - Retry pending outbox relay:
     ```sh
     cargo run -p vroster -- relay-workflow crates/vroster/examples/workflow-plan.json
     ```

