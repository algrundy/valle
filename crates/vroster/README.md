# Vroster

Vroster is Valle's target inventory and batch scheduler. It belongs beside
Vdupe and Vworker because it is shared runtime infrastructure. The same binary
serves different investigations through separate configurations; each running
instance owns one namespace and any number of configured routes. Worlds without
target polling do not need it. Sact target services execute work; Valled
activates a world but does not own the target list or polling loop.

PostgreSQL holds targets, due times, and a durable outbox. Each poll claims up
to `batch_size` due targets per route with `FOR UPDATE SKIP LOCKED`. Target state
and outbox jobs commit together. The relay publishes a batch to an exact
operator-configured JetStream subject and marks rows published only after its
persistence ACK. A target with an unpublished job cannot be claimed again.
The same job IDs can be replayed after a crash between broker ACK and database
commit; consumers must dedupe by `job_id`.

Recurring targets become due a fixed number of seconds after claim. One-shot
targets have no next due time. This intentionally uses a database poll instead
of a cron expression or an in-container timer per target. `batch_size` and
`poll_interval_seconds` bound its dispatch rate. The JSON `payload` is
target-specific, but never selects a broker subject or credential.

The published `TargetBatch` is a producer envelope:

```json
{
  "schema_version": 1,
  "namespace": "yeezy-investigation",
  "route_id": "solana-discovery",
  "jobs": [{
    "schema_version": 1,
    "job_id": "...",
    "deployment_id": "...",
    "target_id": "...",
    "generation": 1,
    "route_id": "solana-discovery",
    "target_key": "<wallet-address>",
    "payload": {"address": "<wallet-address>", "limit": 1000},
    "scheduled_at": "..."
  }]
}
```

It is not yet a Valle `WorkEnvelope` or Vdupe `FetchBatch`. A downstream
adapter must translate each job to its route's contract. The Solana adapter
must send individual finalized transaction fetches through Vdupe; Vroster's
address-level scheduling does not dedupe transactions shared by wallets.

## Try it locally

The example configuration pins one route. Supply a PostgreSQL URL through
`DATABASE_URL`, a broker URL through `NATS_URL`, and authentication through
`NATS_TOKEN_FILE` or `NATS_CREDENTIALS_FILE`. For an unauthenticated loopback
broker only, set `VROSTER_ALLOW_INSECURE_LOCAL=1`. These values stay outside
the config and target documents. Start PostgreSQL and NATS JetStream first.

From the Valle root:

```sh
cargo run -p vroster -- check
cargo run -p vroster -- migrate
cargo run -p vroster -- init-streams
cargo run -p vroster -- upsert crates/vroster/examples/target.json
cargo run -p vroster -- poll-once
cargo run -p vroster -- status
cargo run -p vroster -- serve
```

`init-streams` is a development helper. Normal service startup verifies the
existing file-backed streams and never provisions them. `serve` polls until
SIGTERM or Ctrl-C; failed polls retry at the next interval. Multiple replicas
can safely claim disjoint due rows, but rolling deployments need an
active-revision fence before old and new route configurations overlap.

The next integration is a route consumer that produces the actual worker or
Vdupe envelope, followed by cursor updates from completed captures.
