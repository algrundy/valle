# Step 5: Complete the focused runtime-event integration test

This test proves the transport and projector without requiring Docker or a
real `vworker` process.

## Global implementation rule

**keep file size as small as logically possible**

Use the shared integration harness from Step 2. Keep each scenario short and
name it for one behavior.

## Required scenarios

### Happy lifecycle

Publish synthetic envelopes through the isolated NATS stream:

```text
Started -> Ready -> Heartbeat -> Stopping -> Stopped
```

For each accepted event, verify:

- One durable inbox receipt.
- Correct current observation.
- Correct runner aggregate.
- Correct deployment aggregate.
- NATS acknowledgement after the database commit.

### Idempotency and ordering

- Redeliver the same event ID and verify a no-op.
- Publish a lower sequence after a higher sequence and verify no regression.
- Publish concurrent first events and verify SQL ordering wins correctly.
- Publish an event from an old incarnation after a new incarnation is active.

### Rejection and dead letter

- Malformed JSON reaches the runtime DLQ.
- Unsupported schema reaches the DLQ.
- Invalid UUID reaches the DLQ rather than retrying forever.
- Subject/payload mismatch reaches the DLQ.
- Unknown deployment is acknowledged without changing state.
- Plan-digest mismatch cannot change state.
- Late events after undeploy cannot reactivate anything.

### Delivery failure

- A transient repository failure NAKs the message.
- Redelivery applies it after the repository recovers.
- A failed DLQ publication leaves the original unacknowledged.

## Test identity

Every scenario must use unique:

- World and deployment IDs.
- Event incarnation.
- Stream and consumer names.
- Subjects.

Do not use the production `valled-runtime-status-v1` consumer.

## Completion gate

- The test exercises actual JetStream publication and acknowledgement.
- It exercises actual PostgreSQL migrations and transactions.
- No scenario depends only on a mocked repository.
- The test passes repeatedly against a clean or previously used development
  stack.

