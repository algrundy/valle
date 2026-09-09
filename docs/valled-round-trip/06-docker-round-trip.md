# Step 6: Build the real Docker round trip

This is the primary local proof that the full daemon path works. It must use a
real worker publisher rather than constructing runtime envelopes in the test.

## Global implementation rule

**keep file size as small as logically possible**

Keep infrastructure setup, deployment, runtime assertions, job assertions, and
cleanup in focused helpers. The scenario should read like a sequence, not like
a second daemon implementation.

## New test

Create a test such as:

```text
crates/valled/tests/docker_runtime_round_trip.rs
```

Mark it ignored when live Docker, NATS, MinIO, and PostgreSQL are unavailable.

## Scenario

1. Start the isolated runtime-event consumer and deadline monitor.
2. Register the real signed component release and prepare the input object.
3. Submit or insert one uniquely named world deployment.
4. Actuate its Docker worker.
5. Do not invoke `reconcile_runtime`.
6. Wait for the worker's real `Started` and `Ready` envelopes to be projected.
7. Verify the current runtime observation is healthy and fresh.
8. Verify the projected identity, plan digest, replica, and runtime kind.
9. Schedule one real job through the control plane.
10. Await the exact result through the temporary result consumer.
11. Verify job, execution, trace, world, and runner identity.
12. Fetch the referenced MinIO object.
13. Verify object contract, size, digest, record count, ordering, and contents.
14. Verify no matching work or runtime dead letter was emitted.
15. Undeploy through the normal explicit cleanup path.
16. Verify the container and its durable work consumer are removed.
17. Verify PostgreSQL desired and observed state is stopped.
18. Shut down all test tasks and remove only test-owned resources.

## Prohibited shortcuts

- Do not call `record_runner_outcome` to manufacture event-projected health.
- Do not call `apply_runtime_event` directly.
- Do not call automatic or manual reconciliation during the happy path.
- Do not publish a synthetic `Ready` event.
- Do not accept only `deployment_workers.status` as proof.

## Relationship to the existing reconciliation test

Keep `docker_nats_reconcile.rs`, but treat it as a manual repair test. Consider
renaming it to `docker_manual_reconcile.rs` so its role is unmistakable.

## Completion gate

- A real `vworker` publishes lifecycle events.
- A real `valled` consumer projects them.
- A real scheduled job produces a verified object.
- The scenario passes with automatic reconciliation disabled.

