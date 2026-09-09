# Step 2: Isolate integration-test infrastructure

Build safe, reusable fixtures before adding more end-to-end cases.

## Global implementation rule

**keep file size as small as logically possible**

Put shared setup in focused test-support modules. Do not duplicate database
fixtures, NATS publishing, deadline startup, and cleanup across every test.

## Required changes

### Parameterize runtime-event topology

Tests must not use the production durable consumer name or steal messages from
a running development daemon.

Allow tests to specify:

- Runtime-event stream name.
- Runtime-event subject prefix or exact wildcard.
- Durable consumer name.
- Dead-letter stream and subject.
- Retention and heartbeat timeout.

Generate a unique suffix per test with `Uuid::now_v7()`.

Production defaults must remain stable and explicit.

### Create a test harness

The harness should own:

- A migrated PostgreSQL connection pool.
- One NATS client and JetStream context.
- Unique stream, consumer, and subject names.
- A uniquely named world and deployment fixture.
- Runtime consumer and deadline-monitor tasks.
- Shutdown channels.
- Cleanup for only the resources it created.

Prefer a small struct with methods such as:

```text
start_runtime_consumer
insert_deployment
publish_runtime_event
await_projection
shutdown
cleanup
```

Do not expose raw setup details to every test.

### Avoid fixed sleeps

Use bounded condition waits with clear diagnostics. A condition helper may
poll PostgreSQL for test observation, but it must:

- Have a hard deadline.
- Use a short interval.
- Return the last observed value in its timeout error.
- Never be used by production daemon logic.

For NATS messages, prefer awaiting a consumer rather than repeatedly reading
raw stream state.

### Serialize shared-infrastructure tests

If tests share one developer PostgreSQL/NATS instance, run them with one test
thread or protect them with unique names and deterministic cleanup. Document
the supported invocation.

Never purge a production-named stream as test cleanup.

## Completion gate

- Two integration tests can run consecutively without seeing each other's
  messages or database rows.
- Running tests beside a development daemon cannot consume daemon messages.
- Every spawned task shuts down within a bounded timeout.
- Test cleanup targets only unique test resources.
- The harness is smaller than the test scenarios that use it.

