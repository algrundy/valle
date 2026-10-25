# vdupe

Persistent deduplication **before** Solana RPC fetching. PostgreSQL remembers
which finalized transactions and bounded history pages have already been queued,
across overlapping wallets, batches, producer retries and investigation runs.
JetStream transports candidate batches, existing Valle `WorkEnvelope`s and
`ResultEnvelope`s. This crate does not itself call RPC or decode transactions.

The original chain-scoped `DedupeKey` and `FeedbackPolicy` remain available.
This service does **not** yet activate graph feedback edges or assemble arbitrary
multi-input feedback jobs. Fetch identity is separate because a new causal chain
must not trigger another download of the same transaction.

A second, separate admission path handles **observation-scoped page fetches**
for vproxy and vnet; see [Page fetches](#page-fetches). It has its own tables,
authority file and streams, and leaves the Solana contract unchanged.

## What is implemented

- PostgreSQL migrations, a durable fetch ledger, and an atomic claim + outbox
  insert using a single bulk SQL statement (`ON CONFLICT DO NOTHING`). Batches
  contain up to 1,000 candidates; duplicate candidates inside a batch are safe.
- Explicit-ACK durable JetStream consumers. Source ACK follows database commit.
  Validation failures go to a durable dead-letter stream before termination;
  transient database failures are negatively acknowledged for delayed retry.
- An outbox relay with `FOR UPDATE SKIP LOCKED` for multiple replicas. It marks
  publication only after JetStream's persistence ACK. Broker failures retain the
  row. NATS message ID and worker idempotency key remain stable on publish replay.
- Completion recorded from durable result references, operator status lookup,
  and explicit recovery via `retry`. A retry retains the claim, advances its
  generation, and fences late results from the previous job.
- Operator-pinned authority: cluster, data scope, system, tram, component binding,
  exact signed descriptor reference, input/output contracts, and exact subjects.
  Candidates cannot select a destination or widen that authority. The canonical
  request digest and byte count must match the work input object reference.
- NATS credentials-file or token configuration. Unauthenticated access requires
  an explicit development flag and the standard loopback URL. PostgreSQL uses
  `DATABASE_URL` (TLS supported). RPC keys stay with sact, never in fetch identity.

## Fetch identity

`FetchRequest` is a typed JSON document, for example:

```json
{
  "cluster": "solana-mainnet-beta",
  "operation": {
    "method": "get_transaction",
    "signature": "<transaction signature>",
    "encoding": "json",
    "max_supported_transaction_version": 0
  }
}
```

`get_signatures_for_address` instead contains `address`, a required exclusive
`before` signature, optional `until` (serialize `null` when absent), and `limit`
(1–1,000). `FetchRequest::rpc_call()` supplies the actual Solana RPC method and
parameters, always with `commitment: finalized`.

The BLAKE3 key includes a schema domain, operator namespace, dataset revision,
data scope, target binding, input/output contracts, cluster and complete typed
request. It excludes run/job/trace IDs, which wallet discovered a transaction,
provider URL, descriptor storage location, and input-object storage location.
Signatures remain case-sensitive. Change `dataset_revision` deliberately when
an upgraded representation needs a fresh download; do not change it every run.
Use a stable cluster identifier (ideally its genesis hash) and namespace.

A moving/latest history page is intentionally **not** a permanent dedupe key.
Discover the newest signatures separately, dedupe each transaction signature,
and then submit anchored historical pages. This avoids permanently suppressing
new history just because an account was previously scanned. Live Yellowstone
messages must reach finality before being treated as this finalized dataset.
Do not collapse multiple instructions/transfers into one fact: this is fetch
identity, not downstream event/fact identity.

## Connect sact / the YZY investigation

1. Read Dune rows in bounded batches and extract transaction signatures. Two
   million seed rows need not mean two million distinct transactions. A seed
   signature is not proof that a raw transaction is already stored.
2. Build each typed `FetchRequest`. Serialize with `canonical_bytes()` and store
   those **exact bytes**, without pretty-printing/trailing newlines, in the
   existing object store. `digest()` gives its BLAKE3 `ContentDigest`.
3. Construct a `FetchCandidate { request, work }`: `work` is Valle's existing
   `WorkEnvelope`, with exactly one input pointing to those bytes and the pinned
   input contract. Use the activated worker's real descriptor, binding and scope.
   Caller-supplied job ID/idempotency key are validated, then replaced by vdupe's
   stable fetch ID. Expiring execution deadlines are rejected so backlogged jobs
   don't silently become unusable.
4. Publish `FetchBatch { schema_version: 1, candidates: [...] }` to the authority's
   `input_subject`, waiting for a JetStream ACK. Split by both candidate count and
   broker payload limit; the adapter's upper bound is 8 MiB, but NATS commonly
   has a smaller configured payload limit. Start with 100 candidates per message.
5. The worker consumes its normal `work_subject`, loads the request and calls
   the configured RPC adapter. It stores the raw response, then publishes its
   normal `ResultEnvelope` on `result_subject` with the pinned output contract.
   The worker/sact integration must treat RPC errors, rate limits and null
   transaction responses as retries, **not successful completions**. A successful
   empty history page can be a stored result with zero emitted records.
6. Repeating a signature or page is harmless: vdupe keeps the existing claim and
   does not enqueue another job. Trace/status uses `Authority::key()` or `check`.

The producer and per-transaction consumer wiring inside **sact is a separate
integration point**, not changed by this crate. Sending directly to a worker or
running a monolithic address backfill that fetches transactions internally
bypasses this gate. Route the individual fetches through vdupe before invoking
RPC; deduping an address-level backfill alone will not remove overlap between
wallets. Carbon/Vixen decoding can follow raw fetching independently.

## Page fetches

Page fetches use different identity rules from finalized Solana data. The same
URL fetched in a later scheduled observation is **new work**, so the key
covers the observation, not the URL alone:

```text
BLAKE3("vdupe.page.v1", namespace, dataset_revision, scope, target, method, path,
       user_agent_profile, capture_policy, instruction, observation_key)
```

Retries and duplicate submissions of one observation collapse into one claim.
A later `observation_key` produces a new claim and a new capture. The wire
format is in [`crates/vcapture`](../vcapture/README.md).

- **Authority**: an operator-owned JSON file
  ([example](examples/page-authority.example.json)) naming the namespace,
  dataset revision, scope, subjects and **producers**. Each producer has an
  HMAC key file (≥ 32 bytes, mode 0600) and a grant listing the target
  aliases, user-agent profiles, capture policies and instruction templates it
  may select. Origins, credentials and headers are not vdupe's concern:
  vproxy resolves the names.
- **Authentication**: every submission carries
  `Vcapture-Signature: v1=<HMAC-SHA256 of the exact payload>`. Unsigned,
  forged, unknown-producer or out-of-grant submissions are quarantined whole,
  with a generic reason.
- **Durability**: claim and outbox commit in one statement, in
  `vdupe_page_fetches` and `vdupe_page_outbox` (migration `0002`). vdupe
  stores job identity and dispatch state, never response bodies. The relay
  locks up to 128 pending rows (`SKIP LOCKED`), publishes them concurrently
  with `Nats-Msg-Id = job_id`, and marks as published only the rows whose
  JetStream persistence ACK arrived.
- **Completion**: only vnet's `CaptureReceipt` (after the WARC record,
  Parquet file and capture-ID index are committed) marks a page fetch
  complete. Any generation's receipt completes it, since the capture ID is
  per observation. vproxy's terminal `FetchFailure` marks it failed, fenced to
  the current generation. An HTTP response without a receipt is never
  completion.
- **Recovery**: `vdupe page retry <key>` advances the generation of a failed
  or lost fetch, keeping its claim and capture ID. Completed fetches can't be
  retried; submit a new observation window instead.

```sh
export VDUPE_PAGE_AUTHORITY_FILE=crates/vdupe/examples/page-authority.example.json
vdupe migrate                      # both ledgers; no authority file needed
vdupe page init-streams            # dev: submit/work/failure/DLQ streams (receipts belong to vnet)
vdupe page check  submission.json  # print fetch keys offline
vdupe page submit submission.json --producer-key-file producer.key   # local producer stand-in
vdupe page serve
vdupe page status <key>            # published / completed / failed + receipt
vdupe page summary                 # admitted / published / completed / failed in the namespace
```

Vroster can act as a producer: a route adapter turns each `TargetJob` into a
page job whose `observation_key` is the scheduled window. That adapter is not
built yet. `crates/vproxy/scripts/e2e.sh` runs the whole path locally.

## Run locally

From the Valle workspace root, start the provided development dependencies:

```sh
podman compose -f crates/vdupe/compose.yaml up -d
export DATABASE_URL='postgres://vdupe:vdupe-local-dev-only@127.0.0.1:5438/vdupe'
export NATS_URL='nats://127.0.0.1:4228'
export NATS_TOKEN='vdupe-local-dev-only'
```

`docker compose` also works. Volumes persist between restarts. The development
credentials in this example are local placeholders, not RPC keys.

For a repeatable **transport-only** fixture (three candidates, two unique keys):

```sh
cargo run -p vdupe --example fixture -- /tmp/vdupe-demo
export VDUPE_AUTHORITY_FILE=/tmp/vdupe-demo/authority.json
cargo run -p vdupe -- check /tmp/vdupe-demo/batch.json
cargo run -p vdupe -- migrate
cargo run -p vdupe -- init-streams
cargo run -p vdupe -- serve
```

In another terminal with the same environment:

```sh
cargo run -p vdupe -- submit /tmp/vdupe-demo/batch.json
cargo run -p vdupe -- submit /tmp/vdupe-demo/batch.json
cargo run -p vdupe -- status <key-printed-by-check>
```

Logs report inserted/duplicate counts: only two jobs are created across both
submissions. Status distinguishes publication from completion. The fixture has
synthetic signatures and a placeholder descriptor signature; it deliberately
cannot invoke a real worker. For a real run, replace the authority with the
activated plan's values and upload the canonical inputs to their referenced
locations. The fixture generator writes the matching input bytes locally.

For a terminally failed job, stop/reconcile the old worker job first, then:

```sh
cargo run -p vdupe -- retry <fetch-key>
```

This is operator-controlled recovery, not a timed lease: automatic expiration
could schedule another costly fetch while the first was still running.
Completed fetches cannot be retried; a deliberate new dataset revision allows a
fresh acquisition. Ordinary transient failures should use worker/NATS redelivery.

## Delivery, retention and authority boundaries

Delivery is **at least once**, not exactly once. A crash between broker publish
and database commit can replay the same worker envelope. JetStream suppresses
that replay within its duplicate window; outside that window, the worker must
honor `job.idempotency_key` or reuse a stored raw result. vdupe prevents repeat
scheduling caused by discovery, but cannot promise a remote RPC is never repeated
after an ambiguous worker/network failure. No global worker idempotency layer
is added here.

Claims have no automatic TTL: deletion permits another acquisition. Outbox rows
remain for inspection. Development streams use file storage, no expiry and
`DiscardNew`, so a full broker rejects new publications for later retry instead
of silently evicting old work. Their default retention keeps acknowledged
messages too; monitor disk use and explicitly archive/purge acknowledged data.
Do not purge pending work. No partitioning or Bloom filter is necessary for this
initial implementation. Keep namespace/authority consistent across replicas;
changing the destination or descriptor while old work is pending requires
reconciling that old queue. Use a dedicated vdupe database (or schema/search path); its SQLx migration history
must not share a table with valled's migrations. Migrations are explicit, not run
on every startup.

The authority JSON is operator-owned and must not be writable by request
producers. Incoming envelopes are not cryptographically signed here; trusted
NATS publishers and the operator config form the initial boundary. The worker
remains responsible for descriptor signature and input object digest validation.
Database completion proves a trusted worker supplied a durable reference; vdupe
does not download or semantically validate that object's contents.

For later cloud deployment, issue separate NATS credentials with subject ACLs:
producers publish candidates only; workers consume work and publish results;
vdupe consumes candidates/results and publishes work/dead letters. Also grant
the relevant JetStream API and ACK subjects, and use TLS, a restricted database
role, secret delivery/rotation, and authenticated authority provisioning. A
single shared local token is a scaffold, not tenant-grade authorization. Subject
names and caller-supplied identity fields alone are not authentication.

Invalid batches are quarantined as a unit. The dead-letter record includes
source stream/sequence, reason, payload hash/length and the first 16 KiB for
inspection (larger originals remain in a limits-retention source stream until
operator cleanup). Logs omit payload bodies and connection credentials.

## Tests

```sh
cargo test -p vdupe
cargo clippy -p vdupe --all-targets --no-deps -- -D warnings
```

Run the opt-in integration test against isolated services with permission to
create a temporary schema and streams:

```sh
export VDUPE_TEST_DATABASE_URL="$DATABASE_URL"
export VDUPE_TEST_NATS_URL="$NATS_URL"
export VDUPE_TEST_NATS_TOKEN="$NATS_TOKEN"
cargo test -p vdupe --test durable -- --ignored --nocapture
cargo test -p vdupe --test page_durable -- --ignored --nocapture
```

It covers concurrent overlapping batches, restart replay, database rollback on
outbox failure, unavailable broker streams, durable publication, publish replay,
retry generations, stale/duplicate results, completion and poison messages.
`page_durable` covers racing duplicate page submissions, claim/outbox rollback,
the window split, forged or unsigned submissions, generation-fenced failures,
receipt-only completion and summary counts.
It deletes its schema/streams on success; use isolated disposable services so a
failed assertion cannot leave test data in an investigation database.
