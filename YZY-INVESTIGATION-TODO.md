# YZY investigation: seed data → automated traces → evidence in Vux

Status: proposed implementation plan, grounded in the repositories on 2026-09-19.
Scope: Valle, the existing sact Vtrace service, the required vact components, and
Vux. Start locally with one operator. The goal is to press **Run sample trace**,
see real transactions and facts, inspect their evidence, and understand failures.
Then make that same path resumable for the approximately two million Dune seed
rows. Do not make the first useful run depend on every production feature.

## Current starting point

| Area | What exists | What still blocks this investigation |
| --- | --- | --- |
| Vux | Sources, field inference, fact mapping, pipeline preview, spatial search and provenance UI | These investigation surfaces use fixtures/local storage. Upload is capped at 2 MB; only 100 preview rows persist. Real ingestion, execution and query APIs must replace the mocks. |
| sact Vtrace | Bounded `POST /v1/traces`, paged Solana RPC, Carbon SPL Token decoding, deterministic transfer fact IDs, direct ClickHouse sink, partial receipts with `next_cursor` | `/v1/invoke` returns not implemented; RPC fetches happen inside the address walk; no durable cross-trace fetch gate. Raw evidence retention and restart checkpoints need wiring. |
| vdupe | PostgreSQL fetch ledger/outbox, JetStream adapters, completion/retry, authority-pinned request and output contracts; separate observation-scoped **page** admission with HMAC-authenticated producers and receipt-only completion | Connect actual Solana producers and workers. This dedupes finalized fetch jobs, not arbitrary address scans or fact inserts. General feedback routing remains a separate unfinished feature. |
| vproxy | Pingora 0.9 egress + JetStream capture worker: operator-pinned target aliases, pinned-IP SSRF/rebinding checks, per-hop redirect policy, TLS verification, credential aliases, limits/backoff, staged bodies + create-once manifests, capture references for vnet ([README](crates/vproxy/README.md)) | Browser-side/intercepted capture; Vroster → page-job adapter; orphan staging sweeper. |
| vnet | Durable JetStream consumer: verifies staged bytes, deterministic validated WARC/1.1 records in Parquet, create-once capture-ID index, durable receipts, replay/conflict handling, live `check` ([README](crates/vnet/README.md)) | Bounded evidence retrieval API for Vux; unindexed-row compaction. |
| Deno | Source/resource HTTP scripts and browser/flow scripts | No finished template/job runtime. Simple source fetches currently accept GET/HEAD; JSON APIs need POST/body support. Container recipes and worker paths need repair. |
| Deployment | Vworker native-service lane and resource machinery | Valle Core currently lists MinIO, PostgreSQL and ClickHouse resource kinds; add the Solana RPC/approved HTTP resource path. Pin the Vtrace invocation contract. |

Reviewed sources: [Vtrace README](../sact/README.md#vtrace),
[Vtrace application](../sact/services/rust/vtrace/src/app.rs),
[Vtrace TODO](../sact/TODO.md#vtrace), [vdupe](crates/vdupe/README.md),
[Vnet ingest](crates/vnet/src/ingest.rs), [Deno workers](deno/workers),
and [Vux preview](vux/README.md).
These are source-review findings, not a fresh live verification of Vtrace or
ClickHouse. Yellowstone and Vixen are not present in the reviewed Vtrace runtime;
plan them as later adapters, not dependencies of historical RPC backfill.

## Ownership and execution direction

```text
Vux → Vapi → persisted investigation + run intent
                 ↓
        seed importer / trace planner → durable frontier and checkpoints (PostgreSQL)
                 ↓
       signature discovery → vdupe → JetStream work → transaction fetch
                 ↓                                      ↓
      bounded follow-up work                 immutable raw evidence + receipt
                 ↑                                      ↓
      new qualifying relationships ← Vtrace normalization / Carbon decoding
                                                        ↓
                                 facts → query/index projection → Vapi → Vux

Deno simple or Playwright → vproxy → capture transport → vnet → evidence objects
```

- **Valled deploys and reconciles** services, bindings and resources. It does not
  walk wallets, generate each page, or continuously feed Deno jobs.
- **Vworker and JetStream deliver work.** A trace-planning component/service owns
  continuation rules and the durable frontier. It can run in the service lane.
- **Vtrace owns Solana interpretation.** Reuse its normalized transaction and
  Carbon/fact pipeline; do not rebuild decoding in TypeScript.
- **vdupe owns fetch admission.** PostgreSQL separately records investigation
  membership, address coverage, continuation state and decisions. Neither a
  browser session nor an in-memory queue is the authority.
- **Deno owns HTTP/browser templates**, not a second competing Solana backfill
  engine. A simple template can call an approved API or service where useful.
- **vproxy handles HTTP egress and capture; vnet persists evidence.** For Vtrace's
  Rust RPC client, prefer explicit response capture in its source adapter; it
  can feed the same evidence contract without decrypting HTTPS in a proxy.

## Milestone 1 — One real trace visible in Vux

- [ ] Choose a small, explicit fixture from the actual Dune export: initially
  100–1,000 rows and one known address. Record the export hash, query/export ID
  if available, schema, UTC bounds and selected mint. Verify the cluster/mint
  rather than identifying the asset by ticker alone; do not assume a date range
  from the name of the investigation.
- [ ] Inspect actual seed columns before fixing component contracts. Distinguish
  transaction signatures, instruction/event rows, wallets, token accounts,
  amounts and timestamps. Preserve raw amounts/identifiers losslessly.
- [ ] Run the existing authenticated Vtrace `/v1/traces` path with a low signature
  ceiling. Prove the configured sink against a real local ClickHouse instance
  and read the resulting facts back through an investigation query endpoint.
- [ ] Add a Vapi run record with queued/running/partial/completed/failed state,
  request identity, pinned binding, receipt and failure details. Keep the existing
  service authentication path; the browser does not receive provider credentials.
- [ ] Wire Vux **Run sample trace** to that real path and show counts, a trace
  receipt and the first graph/table results. A direct bounded call is enough for
  this milestone; label the lack of durable automatic continuation honestly.
- [ ] Preserve raw transaction evidence in immutable storage and associate its
  digest/reference with the fact's signature, slot and instruction path. Until
  this is wired, display **raw evidence unavailable**, not a fixture substitute.

**Done when:** pressing one button produces real records in Vux; an investigator
can select a transfer, see its source identity, and inspect any capture gap or
failure. Re-running this initial slice is not yet a claim of automated dedupe.

## Milestone 2 — Components and durable trace execution

Proposed component names below are work items, not existing catalog entries.
Use small independently testable contracts and immutable input/output references.

| Component / adapter | Input → output | Work to finish |
| --- | --- | --- |
| `dune-seed-import` | Stored export + mapping → bounded normalized seed batches + rejects + manifest | Stream CSV/Parquet as appropriate; checkpoint chunks, preserve source-row references, count duplicate signatures separately from duplicate events. |
| `solana-signature-discovery` | Address + anchored cursor/window → signatures + continuation receipt | Extract/reuse Vtrace's paging logic. It must expose candidates before downloading each transaction. |
| `solana-fetch-admission` | Typed canonical requests → vdupe candidate batches | Materialize canonical request bytes and pinned `WorkEnvelope` inputs; await durable admission/publication. Keep namespace and dataset revision stable across runs. |
| `solana-transaction-fetch` | Admitted request → raw transaction object + result envelope | Reuse the RPC implementation; enforce finalized request semantics, classify null/429/timeouts, retain raw bytes before completion, honor stable idempotency keys on redelivery. |
| `solana-transfer-extract` | Stored raw transactions → normalized transactions → Vtrace facts | Add a replay/source adapter to Vtrace so decoding does not fetch again. Record extractor version and raw-object provenance. |
| `trace-frontier` | Seed/trace receipts + qualifying facts → next bounded work | Persist address coverage, cursor, depth, policy revision, budgets, parent reason and stop state; enqueue follow-ups atomically with checkpoint updates. |
| `investigation-projection` | Facts + provenance + run state → queryable results | Preserve investigation membership and event identity, expose counters and paged graph relationships; index text where useful. |

- [ ] Define the object contract for “trace this address” and implement Vtrace's
  `/v1/invoke` through the same authorization and pinned-plan checks as
  `/v1/traces`. Return a durable receipt/result reference compatible with Vworker.
- [ ] Choose and implement the invocation shapes for signature discovery,
  per-transaction fetch and stored-raw replay. The existing monolithic address
  trace must use these boundaries for the automated mode. Merely wrapping
  `/v1/traces` in vdupe would still refetch transactions shared by two wallets.
- [ ] Keep **three identities** separate: fetch identity (cluster + transaction
  and representation), transfer identity (signature + instruction path, scoped
  to chain/dataset), and trace coverage (address + bounds + policy). Existing
  vdupe keys and Vtrace fact IDs need a compatibility audit, including cluster
  scope; neither one alone implements all three.
- [ ] Implement replay-safe fact storage/query semantics. Deterministic `fact_id`
  makes this possible, but neither vdupe's fetch ledger nor a future background
  ClickHouse merge guarantees deduplicated query results by itself.
- [ ] Verify `DirectClickhouseSink` as the initial explicit sink. Swap to Vwriter
  when its batch endpoint/backend is ready; make the cutover preserve fact IDs
  and receipts rather than blocking the first trace on that service.
- [ ] Persist frontier claims/leases and continuation outbox records. Renew long
  claims, recover abandoned work, fence stale completions, and advance cursors
  only after required evidence/facts are durable. Coordinate concurrent traces
  so they do not own conflicting coverage checkpoints.
- [ ] Handle `partial` receipts by storing/enqueuing `next_cursor`. A transport
  disconnect or unexpectedly closed source stream must not become “complete”.
  Null/pruned transaction responses remain unresolved gaps, not successful fetches.
- [ ] Test overlapping addresses, same signature in different seed rows,
  multiple transfers inside one transaction, a crash at each commit boundary,
  stale results, retry exhaustion, and restart/replay.

**Done when:** two overlapping traces acquire a shared transaction once in normal
operation, emit each transfer once in the query result, and resume after restart.
Ambiguous network failures remain at-least-once; stored-result reuse/idempotency
must cover worker redelivery beyond JetStream's duplicate window.

## Milestone 3 — Minimum vproxy, vnet and Deno path

### vproxy

- [x] Implement configuration, readiness and the HTTP proxy/egress contract.
  Pin permitted target systems/provider aliases and enforce redirect rules,
  connection/body limits, timeouts, concurrency and provider retry/backoff.
  (Pingora egress on a private socket; see `crates/vproxy/README.md`.)
- [x] Agree the HTTPS capture model before promising response-body capture.
  v1: vproxy itself makes the HTTPS request and captures the decrypted
  response; it does not tunnel CONNECT.
- [ ] Browser evidence: choose and test browser-side response capture or a
  locally trusted capture CA. CONNECT tunneling alone cannot inspect bodies.
- [x] Define the capture transport and a durable capture receipt. Chosen:
  immutable staged objects + a small versioned `CaptureRef` published after
  commit (no JSON byte arrays, no chunk reassembly), and vnet's
  `CaptureReceipt` (`crates/vcapture/README.md`).
- [x] Strip internal routing headers before upstream requests. Resolve logical
  credential aliases locally and exclude tokens/API keys from stored URLs,
  headers and logs. A selected user-agent is allowed policy, not an unrestricted
  override of authority or credential headers.
- [x] Backpressure or fail visibly when capture storage is unavailable; returning
  HTTP 200 upstream is not proof that evidence was persisted.

### vnet

- [x] Replace the current ephemeral NATS subscription with durable ingestion and
  an explicit ACK/receipt boundary. Use bounded JetStream chunks or immutable
  staged objects plus reference envelopes; finalize this contract with vproxy.
- [x] Make incomplete capture state recoverable. Staged objects remove chunk
  reassembly; size/buffer limits, graceful shutdown and corrupt-capture
  quarantine are implemented.
- [ ] Sweep orphaned staged bodies and unindexed Parquet rows (unreachable
  through the index, but they consume storage).
- [x] Commit object bytes and their capture manifest/index before reporting
  durable success. Give a repeated capture ID stable semantics so replay cannot
  silently create another logical capture in a random Parquet file.
- [x] Return a lookup reference containing object digest, Parquet row/record
  location and capture ID (the receipt and index entry).
- [ ] Implement bounded evidence retrieval for Vux.
- [x] Finish real NATS/object-store readiness checks and write/read verification.
  Test interrupted upload, retry, hash mismatch and restart before ACK.

### Deno workers

- [ ] Consolidate the scripts into two explicit runtime images: **simple**
  (HTTP/API, no browser dependency) and **Playwright** (browser/flow templates).
  Repair container COPY/cache/entrypoint paths and pin runtime dependencies.
- [ ] Define a versioned, allowlisted template registry selected by template ID
  and flags/config. Pin its version with the job; do not fetch arbitrary code
  from a URL supplied in a job.
- [ ] Give both runtimes a common job/result/progress/health/drain contract. Use
  Vworker's native-service lane to deploy/invoke them, or document one compatible
  queue adapter. Avoid competing consumers independently dispatching the same job.
- [ ] Extend the simple worker for JSON POST bodies, approved headers/credential
  aliases, user-agent selection, pagination, bounded retries and rate limiting.
  Reuse capture IDs across retries according to the agreed attempt semantics.
- [ ] Finish Playwright context isolation, configured proxy/capture integration,
  session IDs, browser limits and real certificate trust. Remove blanket
  `ignoreHTTPSErrors` and unrestricted runtime permissions where avoidable.
- [ ] Replace “captured via proxy” assumptions with vnet's actual durable receipt.
  Emit result references only when the required evidence is available.
- [ ] Add scheduling after manual runs work. If using `Deno.cron`, make ticks
  enqueue durable work with a schedule/window key and a single-owner claim;
  multiple replicas must not independently run every tick. Keep cursor, dedupe
  and checkpoints in durable storage. Any HTTP cache is an optimization only.

**Done when:** one simple API request and one browser capture can be launched,
replayed and inspected in Vux with real stored evidence. For the earliest crypto
slice, explicit capture in Vtrace can supply evidence while browser support is
finished; do not duplicate the Rust RPC decoder in Deno to satisfy this milestone.

## Milestone 4 — Automated tracing with bounds the investigator controls

- [ ] Store an investigation policy: cluster/mint, UTC window, seed cohort,
  incoming/outgoing direction, maximum depth, addresses, transactions, provider
  concurrency and RPC/time budgets. Enforce both run-wide and per-branch limits.
- [ ] Turn qualifying transfers into follow-up address candidates with an
  explainable parent edge and rule. Preserve wallet versus unresolved token
  account identity; do not imply a wallet belongs to a named person without
  separate evidence. Limit high-fan-out hubs rather than silently exploding work.
- [ ] Translate date bounds into supported scan/filter rules. Vtrace currently
  exposes signature cursors, not a date-window API. Preserve boundary gaps and
  missing block times; distinguish “exhausted this window” from “all history”.
- [ ] Support pause, resume, stop and retry-failed-only through durable run state.
  Pause stops new admissions and drains/checkpoints active work; show that in Vux.
- [ ] Show stop reasons: no new eligible addresses, covered range, depth/budget
  limit, provider gap, unresolved failure, or investigator stop. A partial trace
  must never be presented as comprehensive transaction coverage.
- [ ] Add incremental discovery with last successful finalized coverage and
  overlap reconciliation. Do not permanently dedupe a moving “latest page”.
- [ ] Add Yellowstone monitoring only after restart-safe historical tracing.
  Reconcile streamed and RPC transactions by stable chain identity/finality.
  Evaluate Vixen only where its adapter/parsers add needed coverage; audit
  Token-2022/mint/burn support against the actual seed before claiming coverage.

**Done when:** **Continue tracing** follows a bounded policy without manual page
feeding, can explain every new branch, and can be paused/resumed without losing
or silently duplicating work.

## Proposed Vux workflow

Keep the existing palette and spatial design. Reuse the current surfaces; the
investigator should navigate evidence, not be required to wire infrastructure.

| Step / surface | Investigator action | Real behavior and visible result |
| --- | --- | --- |
| Sources `/upload` | Create “YZY investigation”; upload or select the Dune export | Resumable object-store upload/import manifest. Server-side streaming sample/profile, full row counts, rejects and distinct-signature counts. The browser never holds all two million rows. |
| Inference + Fact map `/facts` | Confirm signature, time, mint, address and amount fields | Save a versioned mapping; preview actual rows and flags. Mark Dune assertions as seed evidence and fetched transactions as separately verified source evidence. |
| Pipeline `/build` | Choose the “Solana trace” preset; inspect its steps | Seed import → discovery/admission → fetch/capture → decode/facts → query. Show binding/provider readiness and actionable missing-resource errors. Advanced users can open the existing composer. |
| Run setup | Choose a small cohort, window and budget; press **Run sample trace** | Show estimated candidate work when knowable, the hard cap and what remains unknown. Validate before submission and assign a durable run ID. |
| Runs + pipeline progress | Watch or pause the run | Real counters: imported/rejected rows, distinct signatures, duplicates skipped, queued/fetched transactions, stored captures, decoded transfers, unique facts, gaps and retries. Separate fetch, persistence and indexing progress. |
| Explore `/search` | Search or choose **Open results** | Start with seed entities and a bounded first page. Map/table share filters and selection; pan/focus/expand request neighbors by cursor. Show loaded-versus-available counts and pending/unindexed data. |
| Relationship drill-down | Select a wallet/transfer; press **Trace this address** or **Continue this branch** | Prefill the investigation policy, display existing coverage, admit only missing eligible work, and stream new results into the branch without rebuilding the whole map. |
| Provenance inspector | Open a transfer's evidence | Dune source row → discovery/run → canonical fetch → raw object/capture → transaction signature/slot/instruction → decoder version → fact. Display exact raw amount and known decimals, with failures/unresolved ownership visible. |
| Automation settings | Enable **Continue tracing** or a recurring update | Persist bounds/schedule and show why each branch was selected. Separate “this batch finished” from “watching for new activity”; stopping either survives reload. |

- [ ] Add Vapi contracts for source manifests/profile/mapping, investigation and
  run commands/status, paged facts/neighbors, search, coverage and evidence lookup.
  Regenerate the existing gRPC-Web client types; keep tokens and provider URLs
  out of browser configuration and response payloads.
- [ ] Connect real search to the backend. Plain search and advanced Tantivy
  syntax must expose supported fields/errors; replace the current local subset.
  Structured graph/fact queries must not depend on text indexing being complete.
- [ ] Persist saved views, filters and mapping versions server-side. Cancel stale
  neighbor requests, dedupe nodes/edges by stable IDs and retain bounded client
  state. Replace the demo's generated neighbors/60-node cap with server paging
  and a measured rendering budget, not an unbounded graph download.
- [ ] Show empty, partial, failed and disconnected states with a concrete action.
  Every result link resolves to the same investigation/run/data revision.

## Milestone 5 — Scale the proven path to the seed dataset

- [ ] Run the same pipeline at roughly 100–1,000 rows, then 10,000, then the full
  export. Require the previous stage's evidence/counter/restart checks before
  raising limits. These are initial test cohorts, not throughput promises.
- [ ] Measure distinct signatures, RPC calls avoided, provider rate-limit time,
  queue depth/age, raw bytes stored, write/query latency and unresolved coverage.
  Derive the full-run time/cost estimate from those measurements.
- [ ] Implement resumable bulk import and rejected-row export; reconcile totals
  so imported rows = accepted + rejected, and accepted rows can map to repeated
  signatures without losing distinct instruction/event identities.
- [ ] Exercise process restarts during import, discovery, fetch, capture and fact
  writes. Re-run the same seed and verify existing successful work is reused.
- [ ] Prove raw evidence retention, idempotent fact queries and paginated Vux
  exploration at representative volume. Make storage/queue retention explicit.
- [ ] Record an operator runbook: configure aliases → start dependencies → import
  seed → sample → inspect → expand → pause/recover. Include gap/retry inspection.

**Ready for the full investigation when:** the real seed can be imported without
browser memory limits, tracing stays bounded and resumes durably, repeated seeds
do not reschedule successful fetches, results appear in Vux as indexing catches
up, and every displayed transfer has either retrievable evidence or an explicit
coverage/provenance gap.

## Local security scope and deliberate deferrals

- [ ] Finish the minimum resource plumbing: a typed Solana RPC/approved HTTP
  resource, operator-pinned target aliases, local mounted credentials, existing
  service authentication and NATS permissions. Never put keys in seed files,
  templates, Valang literals, work envelopes, captured evidence or Vux.
- [ ] Add a local deployment check covering PostgreSQL, JetStream, object store,
  ClickHouse, Vtrace and whichever Deno/capture lane is selected. A missing
  optional browser lane must not falsely fail a pure RPC run.
- [ ] Keep production key registration/rotation, multi-tenant authority and full
  secret-broker integration in the broader [security TODO](todo.md). They are
  not prerequisites for this single-operator local slice.

Do not make the first investigation wait for a generic feedback-graph engine,
unrestricted recursive tracing, every possible decoder, a full browser automation
platform, or real-time subscriptions. Finish the concrete bounded loop above and
use its measured failures to choose the next piece of infrastructure.
