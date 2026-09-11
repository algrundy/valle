# Valle deployment lifecycle

This document describes the deployment and execution lifecycle implemented in
the repository today. It covers the path from a system drawn in Vux to running
Vworker containers, the path taken by a unit of work, the state held in
PostgreSQL, and the behavior of replacement deployments.

It also distinguishes current behavior from planned behavior. In particular,
staged activation and pre-activation candidate cleanup exist; user-triggered
rollback and Undo do not yet exist, even though the revision schema contains a
`rollback_of` field for them.

## The short version

A Vux composition is validated and lowered by VAPI into Valang. Valled accepts
that source through its durable PostgreSQL inbox, compiles it into a manifest
and immutable deployment plans, and publishes the plans to MinIO. Each world is
inserted as a candidate deployment revision. Valled creates deployment-scoped
NATS topology, starts Vworker containers, and requires all runner outcomes to
be healthy before promoting the complete submission.

Promotion is a PostgreSQL transaction. The new candidate becomes active, the
old active revision becomes draining, and the authoritative system plans are
switched to the new deployment together. New work therefore resolves to the
new revision while the previous revision finishes messages already addressed
to it. Once its JetStream consumers report no pending or acknowledgment-pending
messages, Valled removes its consumers and containers and marks it stopped.

If a candidate fails before promotion, Valled leaves the existing active
revision untouched and removes the candidate's runtime resources. This is an
abort of an unactivated candidate, not a rollback.

## Vertical slice

The current system contains two related paths: deployment and job execution.

```text
AUTHORING AND DEPLOYMENT

Vux system builder
    -> VAPI ComposerService
    -> validation and lowering to Valang
    -> PostgreSQL submission inbox
    -> Valled daemon
    -> Valang manifest
    -> deployment and runner plans
    -> MinIO plan objects
    -> candidate deployment rows
    -> deployment-scoped NATS consumers and subjects
    -> Docker-hosted Vworker instances
    -> health gate
    -> atomic plan/activation switch
    -> old revision drain and cleanup

JOB EXECUTION

schedule request
    -> Valled resolves the active system plan
    -> Valled resolves and authorizes a component release
    -> PostgreSQL dispatch outbox
    -> NATS JetStream runner input subject
    -> Vworker validates the pinned plan and signed descriptor
    -> Vworker retrieves WIT, WASM, and input objects from MinIO
    -> Wasmtime executes the component under declared limits/capabilities
    -> output bytes are written to MinIO
    -> result envelope is published to the runner output subject
    -> input message is acknowledged, retried, or dead-lettered
```

The first path makes a world runnable. The second path sends one unit of work
through one active system. The graph drawn by the user is not yet an automatic
pipeline: a result envelope does not currently cause Valled to schedule every
downstream system implied by the Valang topology.

## Major parts and ownership

| Part | Current responsibility |
|---|---|
| Vux | Draws compositions, validates them through VAPI, submits deployments, and polls submission status. |
| VAPI | Owns the Composer API, validates the drawing, lowers it to Valang, and inserts an idempotent Valled submission. |
| Valang | Defines systems, worlds, blueprints, matching, access, and runtime-lane intent; compiles source to a manifest. |
| Valled | Owns authoritative deployment state, immutable revisions, plan publication, runtime actuation, active-plan selection, scheduling, draining, undeploy, and reconciliation. |
| PostgreSQL | Holds submissions, manifests, topology, deployment revisions, worker state, active system plans, jobs, and durable outboxes. |
| MinIO | Holds immutable runner/deployment plans, signed descriptors, WIT contracts, WASM components, input objects, and result objects. |
| NATS JetStream | Carries work, result envelopes, dead letters, audit events, and runtime lifecycle events. |
| Vworker | Loads one immutable runner plan, consumes work for that deployment, verifies authority and artifacts, executes WASM, and publishes results and runtime status. |
| Wasmtime/Vact host | Provides the component-model execution boundary and the narrow host ABI exposed to components. |
| Vact/Vactl | Builds and publishes a WASM component, WIT contract, signed descriptor, and release metadata. It lives in the sibling Vact repository. |
| VGate | Currently authenticates publishers, verifies signed release submissions, and stores accepted release JSON. It is not yet the catalog or deployment authorization authority used by Valled. |
| Snoop | Receives the audit events emitted by workers according to the runner audit plan. |

The concrete live actuator selected by the Valled binary is currently Docker.
`plan-only` is also selectable for development and tests. Kubernetes planning
code exists, but the main daemon does not currently select a Kubernetes runtime
actuator.

## Durable objects and identities

Valle uses content addressing and deployment-scoped runtime identity for two
different reasons.

Plan and artifact identity is immutable:

- The Valang source has a BLAKE3 source digest.
- The compiled manifest has its own digest.
- Every serialized runner plan has a BLAKE3 digest and immutable MinIO object
  reference.
- Component descriptors, WIT contracts, WASM artifacts, inputs, and outputs
  carry immutable object references with digest, size, bucket, and media type.

Runtime identity is revision-specific:

- Every planned world receives a new UUID deployment ID.
- Every world receives a monotonically increasing PostgreSQL revision number.
- Container names include the deployment ID.
- Runner subjects and durable consumer names include the deployment ID.

For example, one runner receives work on a subject shaped like:

```text
valle.deployments.<deployment-uuid>.runners.<runner-id>.runs
```

Its durable consumer is shaped like:

```text
vworker-<deployment-uuid>-<runner-id>
```

This scoping is what allows the active revision, a candidate revision, and a
draining revision to exist concurrently without replacing one another's
containers or colliding on a work-queue consumer filter. Generated names are
routing isolation, not a security boundary; NATS credentials and authorization
must remain the actual security boundary.

## Deployment state model

Deployment state has three independent axes.

| Column | Question answered | Values currently used |
|---|---|---|
| `desired_state` | Should this revision's runtime resources exist? | `running`, `stopped` |
| `activation_state` | What routing role does this revision have? | `candidate`, `active`, `draining`, `inactive` |
| `status` | What runtime condition has Valled recorded? | `planned`, `starting`, `healthy`, `failed`, `stopping`, `stopped` |

The database enforces the relationship between desired and activation state:

```text
desired_state = running -> candidate | active | draining
desired_state = stopped -> inactive
```

It also enforces, per world:

- At most one `active` revision.
- At most one `candidate` revision.
- Any number of immutable historical `inactive` revisions.
- A draining revision may coexist with the new active revision.

The normal state transitions are:

| Phase | `desired_state` | `activation_state` | Typical `status` |
|---|---|---|---|
| Newly staged | `running` | `candidate` | `planned` |
| Candidate starting | `running` | `candidate` | `starting` |
| Candidate verified | `running` | `candidate` | `healthy` |
| Promoted revision | `running` | `active` | `healthy` |
| Replaced revision | `running` | `draining` | normally `healthy` |
| Cleanup requested | `stopped` | `inactive` | `stopping` |
| Cleanup complete | `stopped` | `inactive` | `stopped` |
| Candidate aborted | `stopped` | `inactive` | `failed` |

`status` is intentionally observation rather than authority. Scheduling uses
the active plan table, whose rows identify the deployment revision that
installed them. It does not select an arbitrary healthy deployment.

## Immutable deployment revisions

`system_deployments` is an append-only history for deployment identity and
plan content. A database trigger prevents mutation of fields including the
deployment ID, manifest, world, tenant, stored deployment plan, revision,
`rollback_of`, and creation time. Runtime lifecycle fields remain mutable.

Revisions are allocated while holding a world-scoped PostgreSQL advisory lock.
The pair `(system_id, revision)` is unique. Multi-world operations acquire the
same locks in sorted world-ID order to avoid deadlocks.

The schema already includes:

```text
rollback_of -> system_deployments.id
```

That records the provenance of a future rollback revision. There is presently
no Valled command, repository operation, or VAPI method that creates such a
revision.

## Authoring and submission

### 1. Vux builds a composition

Vux sends symbols, links, settings, space identity, and composition identity to
VAPI's Composer service. The current catalog returned by VAPI is compiled into
VAPI itself; Vux also has a local fallback catalog for development.

Vux first requests a plan. VAPI validates the graph, lowers it to Valang,
compiles that Valang, and runs the pure Valled planner as an additional check.
The returned composition digest represents the exact validated drawing.

### 2. VAPI commits the validated snapshot

VAPI accepts only the `Deploy` intent. It rejects a commit when the submitted
composition digest differs from the digest Vux validated. It lowers the same
snapshot to Valang and writes a submission into Valled's PostgreSQL inbox.

The caller supplies a request key. VAPI namespaces it by space and composition,
and PostgreSQL enforces idempotency across retries and VAPI restarts.

The submission lifecycle is:

```text
pending -> compiling -> deploying -> compiled
                     \-> rejected
```

In the current staged implementation, `compiled` is reached only after the
candidate deployments have been promoted. The older statement that `compiled`
merely means plans were generated is no longer correct.

## Compilation and planning

Valled's daemon claims pending submissions in batches and verifies that the
stored source bytes still match the submitted digest. It selects the requested
Valang language profile and author plane, then compiles the source.

For each world, the planner:

- Generates a new deployment UUID.
- Resolves the systems installed in that world.
- Groups compatible system-lane systems on their declared runner.
- Gives service-lane systems resident runners.
- Produces bindings, read/write access, matching rules, capability grants,
  invocation limits, audit policy, and worker cache/concurrency policy.
- Generates deployment-scoped input, output, dead-letter, and consumer names.
- Serializes each runner plan and computes its immutable object reference.

The Deployer publishes runner plans and the enclosing deployment plans to
MinIO using create-only writes. An existing object with the same content key is
accepted; mutable replacement is not used.

## Staging

After plan publication, Valled stages all worlds in a PostgreSQL transaction.
It records manifest topology, allocates revisions, inserts one candidate row
per world, inserts the candidate's workers, and marks the submission
`deploying` with an extended claim lease.

Staging deliberately does not:

- Change the existing active deployment.
- Replace `active_ecs_system_plans`.
- Send application work to the candidate.

The active revision continues receiving new schedules while candidate runtime
resources are created.

## Actuation and health gate

For each candidate, the Docker actuator:

1. Ensures the shared JetStream streams and the candidate's runner consumers.
2. Confirms the configured Vworker image exists.
3. Removes only stale containers carrying the candidate deployment ID.
4. Starts the requested replicas using deployment-scoped container names.
5. Injects the plan location/digest, deployment and instance identity, NATS
   configuration, MinIO routes, descriptor keyring, output storage, and audit
   configuration.
6. Waits for each instance to pass the Docker/Vworker health probe.

If a runner fails to start, Docker actuation removes instances already started
for that candidate and reports failed outcomes for the unstarted remainder.

Valled then records runner and deployment outcomes. Promotion requires one
outcome per declared runner, every outcome healthy, and completion before the
submission's activation deadline. All worlds in a submission are actuated
before promotion, so promotion is attempted as one batch.

The worker also publishes `Started`, `Ready`, heartbeat, stopping, stopped, and
failed runtime events to NATS. Valled consumes these events independently and
projects them into PostgreSQL. A deadline monitor marks silent instances
unavailable. At present, however, the promotion gate uses the actuator's direct
health result; it does not wait for the NATS runtime-event projection to prove
readiness.

`plan-only` reports synthetic healthy outcomes and therefore allows promotion
without running containers. This is useful for planning tests but must not be
confused with a live deployment.

## Atomic promotion

When every candidate is healthy, Valled opens one PostgreSQL transaction and
locks every affected world in stable order.

For each world it:

1. Changes the previous `active` revision to `draining` if one exists.
2. Changes the healthy `candidate` revision to `active`.
3. Upserts the new runner plans into `active_ecs_system_plans`, recording the
   new deployment ID as their owner.

It then marks the manifest active and the submission compiled before committing
the transaction. If any candidate is not healthy or is no longer a candidate,
the transaction fails and none of the worlds are promoted.

Scheduling reads `active_ecs_system_plans`, so the plan and deployment-role
switch are visible together after commit.

## Pre-activation failure

When topology creation, container startup, or candidate health verification
fails, Valled aborts the candidates rather than changing the active revision.

For each candidate it:

- Sets `desired_state = stopped`.
- Sets `activation_state = inactive`.
- Sets `status = failed` and stores the failure reason.
- Removes the candidate's containers and JetStream consumers.
- Marks its workers stopped and records cleanup completion.
- Marks the manifest deployment failed and rejects the submission.

The failed deployment row remains as history. A cleanup failure is recorded and
does not grant the candidate routing authority.

This behavior provides automatic pre-activation safety: the previous active
revision does not need to be restored because it was never replaced.

## Draining and replacement cleanup

Immediately after promotion, newly scheduled jobs resolve to the new active
plan and its deployment-scoped input subjects. Jobs already written to the old
subjects may still be pending or in flight, so the old revision remains
`running/draining`.

On each automatic runtime-controller pass, Valled checks every draining
deployment's durable consumers. A revision is drained only when every runner
consumer reports:

```text
num_pending = 0
num_ack_pending = 0
```

A missing stream or consumer is treated as already empty, making cleanup
idempotent after a partial previous pass. Other inspection errors leave the
revision draining for a later retry.

Once drained, Valled changes the revision to `stopped/inactive/stopping` and
uses the ordinary undeploy cleanup path. It removes deployment-scoped
containers and consumers, removes runtime instance rows, marks workers stopped,
and finishes the deployment as stopped.

There is currently no drain deadline or operator-selected force policy. A
consumer that never reaches zero can keep a revision draining indefinitely.

## Automatic runtime reconciliation

Normal health projection remains event-driven: Vworkers publish Started,
Ready, Heartbeat, Stopping, Stopped, and Failed envelopes to NATS. Independently,
Valled now runs a non-overlapping runtime-controller pass every 30 seconds by
default. The first pass runs immediately at daemon startup.

The controller serializes two operations in this order:

1. Advance and clean up revisions whose consumers have finished draining.
2. Reconcile PostgreSQL desired state against the attached runtime actuator.

Reconciliation excludes candidate revisions owned by the in-flight activation
path. For every other running deployment it removes unexpected replicas,
probes every expected replica and verifies its immutable identity, updates the
recorded runner/deployment state, and replaces only replicas proven missing,
unhealthy, or pinned to the wrong plan. Healthy sibling replicas are not
restarted. A fully unscoped pass also removes managed Docker containers whose
deployment is no longer recorded as running.

`VALLED_RECONCILIATION_INTERVAL_SECONDS` controls the period. Set it to `0` to
disable the controller for isolated tests or deliberate manual operation. The
`valled reconcile` command remains available to force an immediate pass.

## Explicit undeploy

Valled supports undeploy by world ID or deployment ID. PostgreSQL first records
stop intent and removes active system plans when no running deployment remains.
Runtime resources are removed afterward. Cleanup is idempotent and errors leave
the deployment in a retryable stopping state.

Undeploy is not Undo:

- Undeploy removes runtime intent and active scheduling authority.
- Undo should create a new candidate revision derived from a historical plan.

## Scheduling and one unit of work

A scheduling request names a world, a system, input object references, an
execution context, and an idempotency key. It cannot supply capabilities or
widen the runner's authority.

Valled:

1. Resolves the system's authoritative runner plan from
   `active_ecs_system_plans`.
2. Finds the requested binding in that pinned plan.
3. Resolves a registered component release from Valled's PostgreSQL release
   table.
4. Verifies that the release descriptor fits inside the binding's contracts,
   capabilities, and limits.
5. Builds a work envelope addressed to the input subject in the active plan.
6. Inserts the job and dispatch message into PostgreSQL.

The internal outbox relay publishes that message to JetStream with a stable
message ID, and marks it published only after receiving a JetStream
acknowledgment. Publication failures release the database claim for retry.

## Vworker execution

A Vworker process is pinned at startup to one runner-plan object and expected
digest in MinIO. It obtains the pre-created durable consumer named by that plan.

For each delivery it:

1. Verifies the NATS subject, envelope shape, world ID, runner ID, job deadline,
   binding ID, and input declarations.
2. Authorizes the job against the plan loaded when the worker started.
3. Retrieves the signed component descriptor and verifies its digest,
   signature, schema, payload kind, and trusted signing key.
4. Verifies again that the descriptor is no broader than the selected binding.
5. Retrieves and digest-verifies the WIT contract, WASM artifact, and input
   objects from allowed MinIO routes.
6. Compiles or reuses the component cache entry keyed by WASM and WIT digests.
7. Executes the component through the Vact component-model ABI in Wasmtime.
8. Enforces allowed outputs, output-byte limits, memory/fuel/time limits, and
   configured host capabilities.
9. Writes each output to MinIO under an execution/contract/content-digest key.
10. Publishes a result envelope containing immutable output references.
11. Acknowledges the input only after result publication and required audit
    recording succeed.

Retryable failures are negatively acknowledged for redelivery. Permanent
failures, or deliveries that reach the configured attempt limit, are published
to the deployment runner's dead-letter subject and terminated.

## Release publication and the current authority split

Vactl can publish the component WASM, WIT contract, and signed descriptor to
MinIO and submit the signed `ComponentRelease` JSON to VGate. VGate currently:

- Authenticates publisher bearer tokens by comparing stored BLAKE3 token
  hashes in constant time.
- Validates the release shape.
- Requires the idempotency key to equal the descriptor digest.
- Verifies the release signature against its trusted keyring.
- Stores accepted releases in SQLite by descriptor digest.

Valled does not currently query VGate. Scheduling instead reads Valled's own
PostgreSQL `component_releases` table, populated and activated through the
Valled release CLI. Consequently, publication to VGate alone is not sufficient
to make a release schedulable by Valled.

Deployment compilation also does not currently resolve or reauthorize every
component release. A world can be promoted even if a referenced release is
missing or no longer permitted; that problem is discovered later when a job is
scheduled. Closing this split is one of the most important remaining security
tasks.

## Effects of staged activation

The implemented lifecycle changes system behavior in several important ways:

- A replacement no longer stops the working revision before proving the new
  revision can start.
- Active and candidate containers may exist simultaneously without naming
  collisions.
- Promotion across multiple worlds is transactional at the PostgreSQL
  authority layer.
- New work switches to the promoted revision without sending new jobs to the
  draining revision.
- Old work receives time to finish before its consumer and container are
  removed.
- Failed candidates remain observable as immutable deployment history.
- Deployment revisions can eventually support Undo without rewriting history.
- Storage and runtime usage temporarily increase during staging and draining
  because multiple revisions coexist.

The guarantees stop at the boundaries described above: automatic downstream
pipeline scheduling, VGate-backed release policy, operational Undo, and a fully
proven Docker old/new rollback test are not part of the current implementation.

## Recovery and correctness gaps

The following issues are visible in the current implementation and should be
addressed before treating staged activation as production-safe.

### 0. Keep JetStream stream subject patterns aligned

Runner plans generate subjects shaped like
`valle.deployments.<deployment>.runners.<runner>.runs`. The Docker actuator and
Compose initializer now use `valle.deployments.*.runners.*.runs` and the
corresponding commands/dead-letter forms. Keep all three definitions and their
tests aligned when the topology evolves; a NATS `*` matches exactly one token.
The operator verification is recorded in
[the deployment runbook](deployment-runbook.md).

### 1. Recover expired `deploying` submissions

The claim query currently reclaims `pending` and expired `compiling`
submissions, but not expired `deploying` submissions. A daemon crash after
staging can therefore leave a candidate permanently occupying the world's
single candidate slot.

Add a recovery path that finds expired `deploying` submissions, reconstructs
their stored deployment plans, and either resumes health verification or
aborts and cleans up their candidates deterministically.

### 2. Compensate for promotion and persistence failures

If runtime actuation succeeds but recording health or the promotion transaction
fails, the current error may escape without calling candidate abort. Route every
error after staging through one compensating path that marks candidates
inactive, attempts runtime cleanup, and preserves the original error.

Candidate state changes for a multi-world abort should be recorded atomically
before best-effort external cleanup begins, so a database error cannot leave a
subset looking promotable.

### 3. Remove obsolete active system plans during promotion

Promotion currently upserts the systems present in the new deployment. If a
new world revision removes a system, its old `active_ecs_system_plans` row can
remain schedulable. Promotion should first delete the world's old active plan
set and then insert the complete new set in the same transaction.

### 4. Make promotion health authoritative

Docker actuation directly probes container/Vworker health while runtime events
are projected through a separate path. Decide which signal is authoritative.
The stronger production rule is to require matching `Ready` observations for
the deployment ID, runner ID, plan digest, and required replica count before
promotion.

The current outcome check should also verify runner identities and required
instance counts, not only outcome count and `Healthy` values.

### 5. Separate plan-only success from live activation

The plan-only actuator reports every runner healthy with zero instances. Either
prevent it from promoting an active production revision or expose a distinct
non-serving activation mode so status cannot be mistaken for a live runtime.

### 6. Add a drain deadline and intervention policy

Draining currently waits forever. Add a recorded deadline and an explicit
policy such as continue waiting, dead-letter remaining messages, or authorized
force stop. Force behavior must never be implicit.

### 7. Expose activation state and complete history

Valled stores revision and rollback provenance, but its current submission
status model exposes runtime status without `desired_state` or
`activation_state`. VAPI also collapses deployment results to the latest
revision per world for a submission. Add world-level deployment history and
surface candidate, active, draining, inactive, and failure detail to Vux.

### 8. Enforce work idempotency durably

Work envelopes carry an idempotency key, but the current `jobs` table and
scheduling path do not enforce uniqueness on it. Each scheduling call creates a
fresh dispatch UUID. Add an appropriately scoped unique key and idempotent
replay behavior before callers rely on retries after an ambiguous response.

### 9. Add persistent repair backoff and intervention state

Automatic passes do not overlap, but a permanently broken image, network, or
configuration is retried on every reconciliation interval. Record consecutive
repair failures and a bounded exponential backoff per replica, expose the next
attempt and terminal intervention state, and make an operator override
explicit rather than allowing a hot failure loop.

## Remaining implementation work

Recommended order:

1. Correct the JetStream stream wildcards, then fix deploying-submission
   recovery, promotion compensation, and stale active
   plan removal.
2. Add deployment-time release resolution and authorization.
3. Add VGate release lifecycle states, visibility policy, and a
   principal-filtered catalog.
4. Make VAPI use the VGate-backed catalog instead of its compiled static
   catalog.
5. Implement rollback as creation of a new candidate revision whose
   `rollback_of` points to the selected historical revision.
6. Reissue rollback plans with a fresh deployment ID, regenerated NATS
   subjects/consumer names, and regenerated plan digests; never reuse the old
   runtime identity.
7. Run rollback through the same authorization, staging, health, promotion,
   drain, and abort path as an ordinary deployment.
8. Add idempotent rollback requests and Valled/VAPI endpoints.
9. Add deployment history and Undo controls to Vux.
10. Generate and dispatch downstream work from completed component/service
    envelopes so a Valang topology becomes a continuously running pipeline.
11. Add output consumers/ingestors for ClickHouse facts and indexes rather than
    treating MinIO result objects as the final analytical store.
12. Add durable, scope-correct job idempotency to scheduling and dispatch.
13. Add production authentication and authorization around VAPI, Vux spaces,
    deployment operations, and NATS subjects.

## Verification currently present

The repository contains database-backed staged-activation tests for:

- Active/candidate coexistence.
- One-candidate-per-world enforcement.
- Staging without changing active plans.
- Atomic healthy promotion and old-revision draining.
- Candidate failure leaving the active revision untouched.
- All-or-nothing multi-world promotion.
- Waiting for pending consumer messages before cleanup.
- Desired/activation-state database constraints.

These tests are ignored unless `VALLED_TEST_DATABASE_URL` is configured. Most
use a test actuator rather than real parallel Docker containers and JetStream
traffic. The existing Docker/NATS and acceptance tests cover valuable portions
of runtime creation, scheduling, result publication, and cleanup, but the full
replacement and rollback story still needs a live end-to-end test.

The required final scenarios are:

- Old and new Docker deployments coexist while the candidate starts.
- Work scheduled before promotion completes on the old revision.
- Work scheduled after promotion reaches only the new revision.
- A failed candidate is removed without disrupting the active revision.
- A successful replacement drains and removes the old revision.
- Valled restart during every lifecycle phase converges correctly.
- Rollback creates a new revision and succeeds through the same lifecycle.
- A revoked component prevents both normal activation and rollback.

## Current definition of active

A deployment should be described as operationally active only when all of the
following agree:

- `system_deployments.activation_state = 'active'`
- `system_deployments.desired_state = 'running'`
- `system_deployments.status = 'healthy'`
- `active_ecs_system_plans.deployment_id` identifies that deployment
- The expected Vworker instances are alive with the matching plan digest

PostgreSQL owns routing authority. MinIO owns immutable bytes. NATS transports
commands and observations. The runtime makes the recorded plan real. Keeping
those responsibilities separate is the central rule of the lifecycle.
