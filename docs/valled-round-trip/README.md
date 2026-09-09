# Valled event-driven round-trip completion plan

This directory breaks the remaining event-driven daemon and round-trip work
into ordered, independently verifiable steps.

The runtime and job paths must both be proven:

```text
runtime status:
vworker -> RuntimeEventEnvelope -> NATS -> valled -> PostgreSQL

job execution:
schedule -> PostgreSQL outbox -> NATS -> vworker -> NATS result -> MinIO
```

## Global implementation rule

**keep file size as small as logically possible**

This rule applies to every step. Prefer focused modules, small value objects,
and reusable test fixtures. Do not solve a large file by moving all of it into
a differently named large file.

## Order of work

1. [Harden the runtime-event model and projection](01-runtime-event-correctness.md)
2. [Isolate the integration-test infrastructure](02-test-infrastructure.md)
3. [Make acceptance require event-projected health](03-acceptance-health-gate.md)
4. [Wait for NATS results through a consumer](04-nats-result-waiting.md)
5. [Complete the focused runtime-event integration test](05-runtime-event-integration.md)
6. [Build the real Docker round trip](06-docker-round-trip.md)
7. [Test restarts, silence, shutdown, and undeploy](07-runtime-resilience.md)
8. [Add the Kubernetes-originated status round trip](08-kubernetes-round-trip.md)

Do not combine all steps into one change. Each step has its own completion gate
and should leave the repository compiling and tests passing.

## Existing test roles

- `crates/valled/tests/runtime_events_integration.rs` proves the focused
  NATS-to-projector path.
- `crates/valled/tests/docker_nats_reconcile.rs` proves explicit/manual repair.
  It is not the normal event-driven runtime test.
- `valled acceptance` proves the job data path and must be extended to prove
  that its health precondition came from runtime-event projection.
- A new Docker round-trip test will prove that a real `vworker`, rather than a
  synthetic publisher, emits the lifecycle events consumed by `valled`.

## Definition of done

The daemon is considered round-trip complete when all of the following are
true without invoking automatic runtime reconciliation:

- A worker becomes healthy only after a matching runtime event is projected.
- A scheduled job reaches the correct worker.
- Its result envelope identifies the exact job, execution, trace, and runner.
- The referenced MinIO object has the expected bytes and digest.
- Duplicate and out-of-order runtime events cannot regress status.
- Worker restart creates a new event incarnation and returns to healthy.
- Silent worker death expires to an unavailable state.
- Undeploy remains stopped after all old deadlines and messages arrive.
- The consumer cannot die silently while the daemon keeps reporting service.
- Test NATS consumers cannot steal messages from a development daemon.
- Kubernetes can eventually report failures that occur before `vworker` starts.

