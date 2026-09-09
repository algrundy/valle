# Step 1: Harden runtime-event correctness

Complete this before expanding the round-trip tests. Otherwise the new tests
will encode known lifecycle defects as expected behavior.

## Global implementation rule

**keep file size as small as logically possible**

Split event identity, transition calculation, and SQL projection when they
become independent concepts. Keep test-only builders in test modules or shared
test support rather than production modules.

## Required changes

### Give every worker process an incarnation

The current event ID is based on instance ID plus a sequence that resets when
the process restarts. Docker reuses its container name, so legitimate events
can collide with old inbox rows.

Add an explicit process-incarnation identifier to the runtime envelope. Generate
it once during worker assembly and keep it for the life of that process.

Event identity should include at least:

```text
deployment_id + instance_id + incarnation_id + sequence
```

Sequence ordering must be scoped to the incarnation. A `Started` event from a
new incarnation must be allowed to supersede the prior incarnation for the
same runtime instance name.

Test:

- Restarting a process at sequence 1 is not a duplicate.
- Redeploying the same world/runner/replica does not collide.
- An old-incarnation heartbeat cannot overwrite the new incarnation.

### Enforce ordering in SQL

`SELECT ... FOR UPDATE` cannot lock an observation row that does not exist.
Make the upsert itself conditional so a lower sequence cannot overwrite a
higher sequence during concurrent first-event insertion.

Use an `ON CONFLICT ... DO UPDATE ... WHERE` ordering guard or an equivalent
atomic statement. Treat a zero-row update as stale rather than applied.

Convert `u64` sequence and timestamps to signed database values with checked
conversion. Never use wrapping `as i64` casts for untrusted envelopes.

### Separate permanent and transient failures

The consumer must dead-letter deterministic contract errors, including:

- Invalid deployment UUID.
- Invalid or overflowing timestamp.
- Subject/payload mismatch.
- Unsupported schema version.
- Invalid identifiers or digest.

Only connectivity, timeout, serialization infrastructure, and transaction
failures should be negatively acknowledged for retry.

### Protect stopped deployments

Deadline hydration and expiration must only operate on deployments whose
desired state is `running`.

When undeploy succeeds:

- Retire or delete active runtime observations.
- Prevent existing in-memory deadlines from changing stopped state.
- Make the expiration SQL itself conditional on running desired state.

The database guard is mandatory even if the in-memory deadline is removed.

### Define stopped-under-running behavior

If a required instance publishes `Stopped` while the deployment still desires
replicas, the runner cannot remain `starting` forever.

Choose and document one rule:

- Immediately mark it unavailable/failed, or
- Enter a replacement grace period and fail when that deadline expires.

Add a corresponding test. Do not silently remove its deadline with no later
state transition.

### Retry expiration writes

If the deadline monitor cannot mark an observation stale because PostgreSQL is
temporarily unavailable, reschedule the same fingerprint with bounded backoff.
A silent worker cannot be expected to produce another heartbeat that repairs
the missed expiration.

### Supervise the consumer

The daemon must observe unexpected completion of the runtime-event consumer.
Either restart it with bounded backoff or terminate the daemon so the process
supervisor restarts it. Logging an error in a detached task is insufficient.

## Completion gate

- Unit tests cover incarnation, checked conversion, and transition rules.
- Database tests cover concurrent/out-of-order upserts.
- A stopped deployment cannot become healthy, starting, or failed later.
- A simulated expiration-write failure is retried successfully.
- A simulated consumer exit is visible to the daemon supervisor.
- `cargo test -p core -p vworker -p valled` passes.
- `git diff --check` passes.

