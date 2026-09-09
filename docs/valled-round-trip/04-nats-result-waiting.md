# Step 4: Await results through a NATS consumer

The current acceptance helper repeatedly calls
`get_first_raw_message_by_subject`. Replace this raw stream inspection loop
with a temporary JetStream consumer.

## Global implementation rule

**keep file size as small as logically possible**

Implement consumer creation and cleanup as a small helper. Keep result matching
and output verification separate.

## Required changes

Before scheduling work:

1. Determine the exact result subject.
2. Capture the commands stream's current sequence or current time.
3. Create a uniquely named temporary consumer filtered to that result subject.
4. Configure delivery to begin after the captured baseline.

After scheduling:

1. Await consumer messages with `tokio::time::timeout`.
2. Deserialize `ResultEnvelope`.
3. Match world, runner, job, execution, and trace identity.
4. Ignore unrelated results without extending the overall timeout.
5. Acknowledge messages according to the test consumer's retention behavior.
6. Delete the temporary consumer on success, failure, and timeout.

Do not use a durable production consumer for acceptance.

## Dead-letter observation

Create a separate temporary consumer for the exact work dead-letter subject,
starting at the same scheduling boundary.

Do not declare `no_dead_letters` immediately after finding a result if a
matching dead letter could still be in flight. Use a short, bounded quiet
window or validate the worker's terminal acknowledgement semantics.

## Diagnostics

On timeout, include:

- Expected subject.
- Starting sequence.
- Number of messages inspected.
- Identities of nonmatching envelopes, with sensitive payloads omitted.

## Tests

- A matching result completes immediately.
- An unrelated result is ignored.
- Timeout is bounded even under unrelated message traffic.
- Consumer cleanup occurs on every exit path.
- A matching dead letter fails the report.

## Completion gate

- Acceptance no longer calls `get_first_raw_message_by_subject` in a polling
  loop.
- It receives new results through an isolated temporary consumer.
- Repeated acceptance runs do not share consumer state.

