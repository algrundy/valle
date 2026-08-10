# Virgild

Virgild is Virgil's control plane. It catalogs immutable component releases,
selects an active release, constructs tenant-aware jobs, and atomically records
jobs with a Postgres outbox. A relay publishes those envelopes to NATS
JetStream with the job ID as the deduplication ID.

It does **not** retrieve or cache WASM, execute components, parse documents, or
perform extraction. The generic `vworker` owns those mechanisms.

```text
Virlang/admin intent
       ↓
Virgild resolves logical release
       ↓
Postgres transaction: job + outbox
       ↓
outbox relay → JetStream subject virgil.jobs.<subsystem>
       ↓
vworker verifies and executes the exact resolved Vact component
```

## Current integration seam

The outbox payload is now `core::jobs::ResolvedJob`. Virgild owns logical
release selection; workers receive an exact signed descriptor, exact component
artifact reference, authenticated execution context, granted capabilities,
limits, and immutable input references. There is only one job wire schema.

See `sandbox/README.md` for the local control-plane stack.

## Run

```sh
export DATABASE_URL=postgres://virgil:virgil@127.0.0.1:5432/virgil
export NATS_URL=nats://127.0.0.1:4222
cargo run
```

The NATS JetStream stream must be configured to accept `virgil.jobs.*` before
dispatch. Stream administration is deployment configuration, not daemon startup
behavior.
