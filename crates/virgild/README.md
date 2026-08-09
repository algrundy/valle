# Virgild

Virgild is Virgil's control plane. It catalogs immutable component releases,
selects an active release, constructs tenant-aware jobs, and atomically records
jobs with a Postgres outbox. A relay publishes those envelopes to NATS
JetStream with the job ID as the deduplication ID.

It does **not** retrieve or cache WASM, execute components, parse documents, or
perform extraction. Workers use `vartifact` and `vrun` for those responsibilities.

```text
Virlang/admin intent
       ↓
Virgild resolves logical release
       ↓
Postgres transaction: job + outbox
       ↓
outbox relay → JetStream subject virgil.jobs.<subsystem>
       ↓
Extract/Craft/Tweak worker → vartifact → vrun
```

## Current integration seam

The domain types in this standalone scaffold intentionally mirror the earlier
`proto` work. When placed in the Virgil workspace, replace these definitions
with imports/conversions from the real `proto` crate. Do not maintain two wire
schemas.

## Run

```sh
export DATABASE_URL=postgres://virgil:virgil@127.0.0.1:5432/virgil
export NATS_URL=nats://127.0.0.1:4222
cargo run
```

The NATS JetStream stream must be configured to accept `virgil.jobs.*` before
dispatch. Stream administration is deployment configuration, not daemon startup
behavior.
