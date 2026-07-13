You're on the right track and the separation makes sense. Let me reflect it back cleanly:

**MinIO** — stores the WASM blobs. Gumd has keys to pull them.

**SQLite** — gumd's operational brain. Manifests live here. Step state lives here. Gumd reads manifests, tracks what's running, decides what's next. Completely separate from telemetry.

**ClickHouse** — snoop's domain. Pure telemetry, audit history, performance data. Snoop writes events here. Gumd reads one thing from snoop: "did X succeed or fail." That's the only signal it needs.

The separation is clean because the concerns are genuinely different:

- SQLite is **operational state** — what needs to run, what order, what's pending
- ClickHouse is **observational history** — what happened, when, how long, what it produced

Snoop doesn't need to know about manifests. It just receives events from components and writes them. Gumd doesn't need to query telemetry for anything except the success/failure signal on a specific execution ID.

The signal path is minimal:

```
WASM component executes
  → snoop.emit(execution_id, succeeded/failed)
  → snoop writes to ClickHouse
  → snoop notifies gumd channel: "execution_id X succeeded"
  → gumd looks up execution_id in SQLite
  → finds which manifest node it belongs to
  → marks it complete
  → evaluates what's now eligible
  → pulls next WASM blob from MinIO
  → runs it
```

Gumd never queries ClickHouse directly. It just listens to the snoop channel. SQLite is its only read/write store. That's genuinely stateless in the way you described — the manifest in SQLite is the predetermined script, gumd just follows it reacting to signals.

Worth writing this down as the final architectural decision on the storage split before you start implementing. Three stores, three concerns, clean boundaries.