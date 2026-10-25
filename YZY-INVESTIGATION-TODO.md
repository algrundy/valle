# YZY investigation — small local path

Revised 2026-09-30. This is the working path for one operator and a small cohort.
The full Dune export and automated graph expansion wait until the small run tells
us what they cost. The older plan proposed a component for nearly every stage;
those are responsibilities, not reasons to publish separate components.

## The path to prove

```text
Dune CSV object + small cohort of known transaction signatures
  → Vtrace (configured Solana RPC target, raw capture, Carbon decode)
  → ClickHouse facts
  → Vreader/Vapi → Vux results and provenance
```

Vtrace's current `/v1/traces` path already discovers signatures for an address,
fetches transactions, decodes SPL transfers, and writes facts to ClickHouse. It
is bounded and returns a cursor. It does **not** accept a list of seed
signatures, retain raw transaction responses as durable evidence, or use Vdupe
to reuse a transaction fetched for another address. Those are the concrete gaps.
A Dune row is a lead, not proof of the on-chain transfer it describes.

The Solana RPC provider is an operator-configured target/resource. A fetch job
names a cluster and transaction signature; it does not select a provider URL or
carry an API key. The existing Vdupe `GetTransaction` contract already expresses
that identity. Vtrace can be its producer and fetch executor when that gate is
needed; a separate transaction-fetch component is not required for the local
investigation.

## What happened to the proposed components?

| Old proposed component | Simpler owner |
| --- | --- |
| `dune-seed-import` | Store the export as an immutable object and record its hash/schema. Stream selected rows from it; add a resumable import method only when cohort size requires one. |
| `solana-signature-discovery` | Already in Vtrace's RPC source for address traces. Seed `tx_id` values need no discovery. |
| `solana-fetch-admission` | A thin Vtrace → Vdupe adapter when repeated/parallel fetches justify durable admission. |
| `solana-transaction-fetch` | Vtrace's configured RPC adapter, or a worker mode in the same service behind Vdupe. |
| `solana-transfer-extract` | Vtrace's existing Carbon decoder and fact mapper. Add stored-raw replay there. |
| `trace-frontier` | Later Postgres-backed Vtrace run/coverage state when automatic address expansion exists. |
| `investigation-projection` | Query methods in Vreader/Vapi over facts and run/evidence references. |

None of these needs a vact component merely to exist. Split one out only if it
gets an independent deployment, scaling, or reuse requirement that the service
cannot handle cleanly.

## Next small run

- [ ] Put the Dune export in the object store with a digest, size, schema, mint,
  and source/query reference. Keep the current local CSV for development; do
  not send 700 MB through Vux's browser preview.
- [ ] Choose 3–5 owners and their known `tx_id` values from the shortlist.
  Record why each was chosen and the CSV row reference. Treat the shortlist's
  volume/connection rankings as leads, not findings.
- [ ] Add a bounded **trace these signatures** path inside Vtrace. Reuse its
  configured RPC connection, transaction normalization, Carbon decoder, and
  ClickHouse sink. The existing address trace remains the path for discovering
  neighboring signatures. A small signature list should not require paging an
  address's entire history to reach an old seed transaction.
- [ ] Persist each raw RPC transaction response as an immutable object before
  reporting its fetch successful. Link object digest, cluster, signature, slot,
  and decoder version to emitted facts. A null/pruned response is an unresolved
  gap, not a successful capture.
- [ ] Run those 3–5 signatures, compare mint/amount/accounts with the Dune rows,
  and read the resulting facts back. Record RPC calls, elapsed time, facts,
  disagreements, and missing transactions. One verified transfer is the first
  success criterion.
- [ ] Run Vtrace with [Snoop](crates/snoop/README.md) enabled. Replay one
  successful and one failed request by `x-request-id`; confirm the timeline
  shows the last stage, safe failure code, and an incomplete run when its
  terminal event is absent.
- [ ] Expose that small run through Vapi/Vux: choose the cohort, press **Run
  sample**, see the receipt and a paged fact table/map, then open the Dune row
  and raw transaction reference. Show an explicit gap if raw evidence is absent.

**Done for the first demo:** one click starts a bounded real run, at least one
YZY transaction becomes a queryable fact, and its seed row and on-chain source
can be inspected. No claim of complete historical coverage is needed.

## Sale proceeds and historical value

A `transferred_to` fact is a movement, not evidence of a sale. The seed export
has `amount_usd`, but that is a lead with its own pricing methodology, not a
verified on-chain proceeds figure. Keep token amounts and transaction time as
observed facts; keep USD values as separately sourced derivations.

- [ ] Decode the swap legs of a selected YZY transaction. Identify the YZY
  amount spent and the asset/amount received by the same owner, allowing for
  routed swaps and fees. Link both legs to the signature and instruction paths.
- [ ] For an actual sale, report the **observed proceeds** in the received
  asset. If it is a dollar stablecoin, report its historical USD conversion with
  the rate source stated; if it is SOL or another token, look up that asset's
  historical USD rate at the transaction's block time.
- [ ] Send normalized records that need valuation to a batch enrichment
  step. Vtrace supplies on-chain swaps/transfers; uploads can use Vextract,
  while a Deno worker can emit a normalized record directly when its API result
  is already structured. Pass mint, event time, exact amount, source fact ID
  and evidence reference, never the raw document to a price API.
- [ ] Add a provider-neutral `vprice` service in Sact when the sample needs
  historical rates. Start with a GeckoTerminal adapter; resolve the relevant
  pool, group requests by pool and candle/time bucket, enforce rate limits, and
  cache the returned observation. Check that the YZY period is available before
  depending on the provider. Store mint, pool, interval, USD rate, source,
  retrieval time and raw-response reference. If no reliable rate exists, leave
  USD unknown rather than using today's price.
- [ ] Emit a derived valuation linked to the observed swap and pricing evidence,
  with the quote amount, fees, method, and confidence/coverage flags. Repricing
  must not rewrite the underlying transfer or swap facts. Compare the result
  with Dune's `amount_usd` and explain disagreements.

Observed sale proceeds come from the swap itself; enrichment supplies a USD
rate for a non-USD quote asset or an explicitly labeled market-value estimate
for a non-sale transfer. This service is not a prerequisite for the first
verified transfer, but it becomes the shared enrichment step for both on-chain
and extracted external records.

## Add only after the small path works

- [ ] Integrate Vdupe with Vtrace at the per-finalized-transaction boundary so
  overlapping addresses and duplicate seed rows reuse one raw fetch. Keep
  address coverage and fact identity separate from fetch identity.
- [ ] Persist cursors, limits, retries, and stop reasons for address expansion.
  Keep the continuation loop inside Vtrace/run state until a separate service
  has a demonstrated need. Cap high-fan-out hubs.
- [ ] Stream larger cohorts from the object with checkpoints and rejected-row
  counts. Measure a 150-owner run before considering the full export. Estimate
  provider time, storage, and query load from actual small-run measurements;
  wait for the equipment decision before a long local run.
- [ ] Add replay-safe fact queries and bounded graph pagination. Re-running a
  signature must not display duplicate transfers even if storage is at-least-once.

Deno, Vproxy, and Vnet remain useful for external pages and files, but they are
not prerequisites for Vtrace's Solana RPC path. Production key registration,
rotation, multi-tenant authority, and general deployment hardening remain in
[the root TODO](todo.md), not on the critical path for this local demo.
