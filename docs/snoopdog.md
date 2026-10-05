# Snoop direction

The first working slice is the [local request timeline](../crates/snoop/README.md):
Sact progress events are published to Snoop's local API, durably retained in
JetStream, and replayed by the service's `x-request-id`. It shows the last
reported stage, a safe failure code, and whether a terminal event is missing.
The caller can use the same request ID to inspect private service logs.

Snoop is observational history, not the authority for scheduling, retry,
acknowledgment or run completion. Vtrace and its operational store own those
decisions. ClickHouse can become a searchable projection of Snoop events later;
it is not required to replay one local trace. Keep source data, secrets and
private backend errors out of the event stream.
