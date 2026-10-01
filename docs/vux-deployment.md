# Deploy a Vux map through Valled

The builder now uses the real control-plane intake, not placeholder deployment
receipts. The authoritative state model, staged replacement behavior, runtime
execution path, and current limitations are documented in
[the deployment lifecycle](deployment-lifecycle.md). Commands and operational
diagnosis are in [the deployment runbook](deployment-runbook.md).

```text
Vux map (symbols, links, settings)
  → ComposerService over the existing gRPC-Web connection
  → Vapi validates and lowers the map to Valang
  → Valang compiler + Valled runner-plan validation
  → PostgreSQL submission inbox (same path as `valled submit`)
  → Valled compiles, publishes plans, and actuates the configured runtime
  → Vux polls persisted submission/deployment/runner status
```

## Start the local development stack

Prerequisite: the existing [local Valled demo](../crates/valled/examples/README.md)
has been prepared, including the worker image, object-store buckets and signing
configuration. Keep those settings on the server; never put them in Vux's public
environment. The worker build still requires Valle and Vact as sibling repos.

1. Start PostgreSQL, NATS and MinIO from the repository root:

   ```bash
   docker compose up -d postgres nats minio
   ```

2. Start Valled with the **Docker runtime environment from the existing demo
   guide**, in a terminal that can access Docker:

   ```bash
   cargo run -p valled -- run
   ```

   `VALLE_RUNTIME=docker` and `VALLE_WORKER_IMAGE=valle/vworker:dev` must be set,
   together with the guide's transport, container-network, MinIO and signing
   settings. Valled applies its database migrations on startup. Plan-only mode
   is not a working container deployment.

3. In another terminal, point Vapi at **that same database**:

   ```bash
   VAPI_DATABASE_URL=postgres://valle:valle@127.0.0.1:5432/valle cargo run -p vapi
   ```

   This example uses the repository's development-only credentials. Without
   `VAPI_DATABASE_URL`, authoring and validation work but deployment is explicitly
   disabled. Database failures return an error, never a fabricated receipt.

4. Start Vux:

   ```bash
   cd ../vux
   npm run dev -- --host 127.0.0.1
   ```

   Open `http://127.0.0.1:5173/build/my-pilot`. Vux defaults to Vapi at
   `http://127.0.0.1:50051`; use `PUBLIC_VAPI_URL` only to change that API address.

## Build and submit a map

1. Add root → **SEC filings**. Set **Forms** to `10-K`.
2. With that symbol selected, choose **Add downstream → Extract 10-K**.
3. Optionally connect **Filing index → Tantivy** to include a service runner.
4. Click **Validate**. Missing settings or invalid worker plans appear as
   diagnostics. Compilation alone does not verify registered component releases.
5. Click **Deploy**. Vux validates an immutable snapshot and submits exactly its
   digest. Edits made during validation require another attempt.
6. Watch the submission panel. `pending`/`compiling` mean queued or compiling
   work, and `deploying` means candidate runners are being started and checked.
   With the Docker actuator, `compiled` is recorded only after every candidate
   is healthy and the submission has been promoted. The `plan-only` actuator is
   an explicit exception: it can promote plans without running containers.

The panel includes real submission and deployment IDs, runner states and errors.
Valled stores deployment history by manifest; the panel shows the latest attempt
per world for that source, so an older failed attempt does not mask a newer one.
Polling stops after two minutes or a terminal state. **Check status** observes the
same submission without submitting again. A lost response is safe to retry:
Vux retains the request key in browser storage, and PostgreSQL enforces
idempotency even after Vapi restarts. If storage is unavailable, retry safety is
limited to the current tab. After a rejected/failed/stopped deployment, fix the
cause and use **Submit a new attempt** to deliberately create another submission.

For a server-side inspection of the ID shown in Vux:

```bash
cargo run -p valled -- status --submission-id YOUR_SUBMISSION_UUID
```

## What this does—and does not—prove

- This deploys runner assemblies. It does not schedule an ingestion job, fetch
  SEC filings, or automatically turn each graph edge into a running pipeline.
- Source symbols receive an explicit `<lowered-symbol-name>-request` input
  contract. Declared output ports survive even when no downstream link uses them.
  Workers/services must have signed releases whose real contracts match these
  generated contracts before invocation can succeed; the current palette is not
  a live component-release registry.
- Map settings are preserved in generated Valang `with` values. This task does
  not add new propagation from those values into component invocation payloads.
- Service symbols select the existing service lane; this does not implement
  native service images or a new long-lived component execution model.
- Runtime world IDs include a stable suffix derived from space/composition
  identity, so similarly named maps do not share a runtime by accident.
- Saved drafts are still in Vapi memory and disappear when it restarts. Durable
  draft storage, live Worlds/Runs listings, authentication and authorization
  remain separate work. Keep this unauthenticated development API on loopback.
- Retire/redeploy intents are explicitly refused by Composer for now. Use the
  existing Valled undeploy/reconcile commands for lifecycle management.

## Verification

From the repository root:

```bash
cargo test -p vapi
cargo test -p valang -p valled --lib
cd ../vux
npm test
npm run check
npm run build
```

The TypeScript tests use Node's experimental type transformation (Node 22.7+
with support for `--experimental-transform-types`). No new test framework is
required.

An opt-in test uses an **isolated SQLx test database**, the real submission
repository and Valled daemon, and in-memory object storage. It verifies durable
replay, plan publication and propagation of plan-only actuation failure. It is
not a Docker success test. The database role must be allowed to create test DBs:

```bash
DATABASE_URL=postgres://valle:valle@127.0.0.1:5432/valle \
  cargo test -p vapi composer_inbox_daemon -- --ignored
```

To exercise the browser protocol against a temporary Vapi started **without**
`VAPI_DATABASE_URL`, run from `vux`:

```bash
VAPI_SMOKE_URL=http://127.0.0.1:50051 VAPI_SMOKE_NO_DATABASE=1 npm test
```

That test checks map validation, the protobuf settings round trip, stale digest
rejection and the explicit unconfigured-deployment error. A full Docker launch
still needs the local stack and runtime permissions described above.
