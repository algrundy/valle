# Page search: observed hit shape (unit 1 proof)

Source: `crates/vapi/src/services/execution.rs`, test
`real_texas_filings_hit_page_two_and_stay_scoped`, run against the real
Vextract `document-text-v1` artifacts for Texas filings 101035303 and 101040189.

```
VALLE_PAGE_SEARCH_ARTIFACTS=<dir of <filing>.text.json> \
  cargo test -p vapi page_search -- --ignored --nocapture
```

Query `contribution balance`, scoped to workspace + exact filing ID, one hit per filing:

```json
{
  "workspace_id": "workspace-texas-proof",
  "filing_id": "101035303",
  "artifact_id": "document-text:poppler-pdftotext-layout-v1:sha256:17bd068282b18e444b99feb04a6bf9bc2f2e2107aef35f98ed45384e0aebe979",
  "artifact_digest": "blake3:7670bc6bf708080607f639f35f590a20508a73ae3b13e5a1c2c8bfc6741a5665",
  "page": 2,
  "evidence_ref": "pdf:sha256:17bd068282b18e444b99feb04a6bf9bc2f2e2107aef35f98ed45384e0aebe979#page=2",
  "start": 5052,
  "end": 9678,
  "snippet": "36,418.99 CONTRIBUTION 5. TOTAL POLITICAL CONTRIBUTIONS MAINTAINED AS OF THE LAST DAY OF THE BALANCE"
}
{
  "workspace_id": "workspace-texas-proof",
  "filing_id": "101040189",
  "artifact_id": "document-text:poppler-pdftotext-layout-v1:sha256:d49d14f55fdc826461c0fc62cf0af21520dec49393425854906943d6f63458b3",
  "artifact_digest": "blake3:8aefac82f4e462d899e46f1a424f3483e9664efb43a9bf8e33bbed00d6a7aace",
  "page": 2,
  "evidence_ref": "pdf:sha256:d49d14f55fdc826461c0fc62cf0af21520dec49393425854906943d6f63458b3#page=2",
  "start": 5055,
  "end": 9710,
  "snippet": "42,592.76 CONTRIBUTION 5. TOTAL POLITICAL CONTRIBUTIONS MAINTAINED AS OF THE LAST DAY OF THE BALANCE"
}
```

Field notes for unit 2 (open the exact page):

- `evidence_ref` is the artifact's page locator verbatim; `start`/`end` are
  code-point offsets of that page in `canonical_text`.
- `artifact_digest` is `<algorithm>:<hex>` of the artifact object from its
  `TypedObjectReference`; `None` when the reference did not supply one. In the
  proof it is the BLAKE3 of the artifact file bytes.
- In the live path, Vapi derives `filing_id` from the verified capture's final URL.
- `snippet` collapses layout whitespace for display, so it is not an exact
  substring of the page text.
- Matching is all-terms (conjunction), not adjacency. On the Texas form,
  "CONTRIBUTION" and "BALANCE" are a stacked left-column label, 13 tokens apart
  in reading order, so the strict phrase `"contribution balance"` returns zero hits.

## Served through Vapi (unit 2)

`ExecutionService` in `crates/vapi/proto/valle/v1/vapi.proto`:

- Vroster queues completed outputs that opt into indexing. Vapi verifies the
  capture and extraction before writing the page index. `GetExecutionResult`
  reads the result without writing the index.
- `IndexExecutionResult{result: GetExecutionResultRequest, filing_id}` also
  requires a deployment that opted that output in. An expected filing ID is
  checked against the capture.
- `SearchPages{space_id, filing_id, query ≤256 bytes, limit (0→10, ≤50)}` returns `PageHit`s
  with the shape above.
- `ReadPage{space_id, filing_id, artifact_id, page}` looks up the artifact
  reference indexed in that workspace, re-reads it with digest verification,
  and returns the `ExtractedPage` (text, offsets, `evidence_ref`). If the artifact
  isn't indexed in that workspace, the result is `NOT_FOUND`.

The live index persists under `VAPI_PAGE_INDEX_DIR`. The examples above show
the original fixture hit shape. Live hits also include the world, execution,
and typed contribution balance when the Texas rule produces one.

See [the Texas page search workflow](page-search-happy-path.md) for the
Wallace proof and the live regression that replays actual outbox requests.
