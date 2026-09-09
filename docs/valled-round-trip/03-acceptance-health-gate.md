# Step 3: Require event-projected health in acceptance

The current acceptance command checks `deployment_workers.status`. Docker
actuation can write that field directly, so the check may pass even when the
runtime-event consumer is broken.

## Global implementation rule

**keep file size as small as logically possible**

Keep acceptance orchestration, database observation, NATS observation, and
output verification in separate focused modules. Remove duplicated imports
from the current `accept` module while touching it.

## Required changes

Replace the existing runner-health precondition with a query that proves the
event-driven projection occurred.

For the latest running deployment of the requested world, require:

- `desired_state = 'running'`.
- Every desired runner has at least `desired_replicas` healthy
  `runtime_observations`.
- Observation plan digests match `deployment_workers.plan_digest`.
- Observations belong to the current event incarnation.
- `last_seen_at` is inside the configured heartbeat freshness window.
- At least one accepted `Ready` or `Heartbeat` exists for each desired runner.

Do not accept `deployment_workers.status = 'healthy'` by itself.

## Acceptance report changes

Report runtime health as distinct checks:

```text
runtime_events_received
runtime_instances_healthy
runtime_heartbeats_fresh
```

Include useful failure details:

- Deployment ID.
- Runner ID.
- Desired versus healthy replica count.
- Last event kind and time.
- Observation plan digest versus desired digest.
- Current status and last error.

Avoid exposing credentials or entire event payloads.

## Timing rule

The existing workflow runs `submit --wait` before `acceptance`. Therefore the
acceptance command may have missed the live `Started` and `Ready` publications.
It should verify their durable PostgreSQL projection, not require that they
arrive after acceptance begins.

## Tests

- Direct actuator health without a runtime observation must fail acceptance.
- A healthy, fresh, matching observation must pass.
- A stale heartbeat must fail.
- A plan-digest mismatch must fail.
- Insufficient healthy replicas must fail with counts.
- A stopped or superseded deployment must not be selected.

## Completion gate

- Breaking the runtime-event consumer causes acceptance to fail before work is
  scheduled.
- Restoring the consumer allows acceptance to proceed.
- The report distinguishes runtime projection failure from job execution
  failure.
- No acceptance source file becomes a new monolith.

