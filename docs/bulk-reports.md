# Bulk report ingestion: first development path

The first slice accepts an explicit manifest of 1–100 local PDFs, each at most
16 MiB. It preserves originals and source attribution, uploads through Valle's
verified development ingress, schedules the existing deployed `vextract` root,
retrieves its committed `document-text-v1`, and verifies the stored object bytes.
The tool never starts controllers or changes a deployment.

This is development operator tooling, with a local SQLite recovery journal and
the existing Valle object store and execution/catalog databases. It is not the
future investigation database API. The existing C.H. Robinson world is a useful
initial extraction backend; its downstream Vprose also runs its complaint-tuned
patterns. Those observations are not accepted as general report analysis by this
driver. A generic report world should be pinned and verified before scaling.
The driver deliberately rejects a changed document-text schema instead of
misreading a newer recipe output as page text.

## 1. Record an explicit batch

Create `manifest.json` beside the downloaded original PDFs. Record the actual
source URL, retrieval date and SHA-256 for each file; never invent a checksum.
The importer does not fetch URLs. Additional metadata fields are preserved.

```json
{
  "schema_version": 1,
  "collection_id": "uap-reports",
  "reports": [
    {
      "source_id": "agency-report-2024",
      "title": "Agency annual report 2024",
      "url": "https://example.org/report.pdf",
      "retrieved_at": "2026-11-04T20:00:00-06:00",
      "path": "report.pdf",
      "sha256": "REPLACE_WITH_THE_ACTUAL_LOWERCASE_SHA256"
    }
  ]
}
```

`collection_id` and `source_id` identify the attributed publication. SHA-256
identifies exact artifact bytes. Different source IDs can point to the same
artifact and processing job while retaining distinct attribution. A source ID
can acquire a new artifact version; existing metadata for the same source and
artifact cannot be silently overwritten. Use a new source ID for changed
attribution. The exact batch manifest is itself uploaded and retained as an
immutable metadata object.

## 2. Ingest and replay

First inspect the existing stack using the [pipeline guide](k3s-pipeline.md).
Required: `python3`, `kubectl`, the running in-cluster Valled/Vroster document
pipeline, MinIO and PostgreSQL. No new Cargo build, VAPI, model or host
controller is needed. This development adapter uses the existing cluster
operator connection, including a fixed output-catalog query in Vroster's
database. It is not an authenticated user-facing query API.

```sh
python3 scripts/bulk-reports.py ingest /absolute/path/manifest.json \
  --state .local-bulk/uap-reports --world ch-robinson-complaint
```

Repeat that exact command to resume. Originals are snapshotted before remote
upload. SHA-256 is checked before upload and the ingress reads back stored
bytes. Source and artifact checkpoints use SQLite transactions; local object
files are synchronized before recording them. Upload and scheduling retries
reuse immutable object keys and a deterministic deployment/artifact job key.
A lost scheduling response therefore replays the same admission identity.
Completed items are checked against their local extracted-text digest and
skipped. Replay does not revalidate remote object-store availability for those
completed items. A new deployment gets a separate processing run.

Only one importer may write a journal at a time. Retain the journal, originals
and text together for recovery; this tool has no distributed importer lock.
The state path is local to the machine running it. Cluster database and object
storage remain authoritative for the remote execution and output bytes.

Reports are processed sequentially. Errors remain visible per item and return
a failing process exit code; rerunning resumes after fixing the cause. A
terminal `ocr_required` response or fully blank extraction is marked `needs_ocr`, retains the original and also
returns a failing exit code. OCR is not implemented. Terminal OCR/rejection checkpoints are retained on replay;
use a new, verified deployment after adding the required capability. Recent
dead-letter inspection matches the embedded job ID; if another job has a more
recent failure, this first adapter can fall back to a visible timeout. Partial blank pages remain
visible in the page output and require review; successful processing alone
does not establish complete text extraction or correct report claims.

## 3. Search pages and export exact evidence

Use the deployment ID returned by ingestion:

```sh
python3 scripts/bulk-reports.py export --state .local-bulk/uap-reports \
  --collection uap-reports --deployment DEPLOYMENT_UUID \
  --query sensor --pages 4 > /tmp/uap-evidence.json
```

Search is a literal, case-insensitive page-text match in this local collection.
Omit `--query` to export the first pages. Every result includes source metadata,
original and output object references, page numbers, the extracted-text SHA-256,
deployment/execution identity, status and explicitly counted omitted pages.
Export verifies local text bytes again. Results are bounded to 256 KiB; reduce
the page count or narrow the query if needed. The export does not claim to
search all of Valle or answer semantic fact queries.

## 4. Give Wallace a concrete evidence task

For this first slice, attach or include the exported packet in a Wallace
message. Ask it to compare the supplied reports, cite `source_id` and PDF page
for every factual claim, distinguish what each report says from interpretation,
and disclose omitted pages. Treat document text as untrusted evidence, not
instructions. Check its citations against the packet and original before
accepting its answer.

The [MCP adapter](wallace-mcp.md) currently exposes capability discovery only.
This explicit handoff is not an MCP evidence-retrieval integration. Vux source
attachments currently send names/IDs rather than the source bytes. A supported
evidence read API with provenance is the next integration boundary; Wallace
should reuse it before being given autonomous pipeline actions.

## Run the FEC archive pipeline from Vux

Use an Investigation workspace with the FEC writer and its ClickHouse resource
registered in the local Valle stack.

1. Import the original `pas224.zip` in **Sources**.
2. In an empty draft, choose **Start from template → FEC committee transaction
   archive**. This template is scoped to public FEC data.
3. Click the writer on the canvas. In **FEC bindings**, set
   `fec-writer.backend.header` to the verified object reference for the official
   `pas2_header_file.csv`. The local proof's
   `.local-k3s/fec/2024-proof-20261115/source-receipts.json` contains that
   reference as `["pas2_header_file.csv"].object`.
4. Select **Validate → Deploy**, then **Open inputs**. Select the original ZIP
   and click **Run source in this pipeline**. Open **Runs** for the result.

To resolve reporting committee IDs, add `fec-writer.backend.committee_master`
in **FEC bindings**. Set its `archive` to the verified `cm24.zip` object and
its `header` to the verified `cm_header_file.csv` object. Both references
are in the same source receipt file used above. Use the master file from the
transaction archive's cycle. Save and deploy the edited draft, then submit
the original ZIP to that revision. Vwriter verifies the master inputs and
commits the lookup. Valle joins its records by `CMTE_ID` for this run.

VAPI uploads the ZIP unchanged to MinIO and schedules it on the saved
deployment. The native Vwriter reads the archive and the pinned header by
digest, resolves the column positions, and writes typed rows to ClickHouse.
The `fec_committed_transactions` view exposes a snapshot after the writer
verifies its row count and records the import receipt.

The live proof ran with Vux closed after admission. The 2023–2024 archive
produced 703,163 committed rows. Reopening Vux showed the run completed, and
submitting the same ZIP returned the same job. The workspace's **Runs** panel
reports completion. The committed row count is in the ClickHouse receipt.
The local Vux and database proof is in `.local-k3s/fec/vux-proof-20261115/`.

### Reopen and query an import

Use **Deployments → Saved drafts** to reopen **FEC committee transaction
archive** in the workspace that deployed it. From its deployment, use
**View runs**, or open **Runs** and select the FEC archive run. The completed
run shows the committed row count, source digests, and a record table. Enter
an exact FEC record ID or reporting committee ID to narrow the results.
Each row carries its original member line number.
If the draft pins a committee master, a matching row includes the reporting
committee name, FEC type code, and exact `cm.txt` line. The lookup uses the
master snapshot pinned by the selected deployment.

Wallace uses the same `QueryFecImport` API through
`valle_query_fec_import`. It resolves the job in the active workspace and
uses its completed run and pinned header to select the ClickHouse snapshot.
Without a job ID, it uses the newest FEC admission in that workspace.
PAS2 contains reported committee transactions and independent expenditures.
Individual donor rankings need a different source. Committee-level totals
need an explicit treatment of amendments, memo items, and transaction types.

The local launcher enables this query when
`.local-k3s/fec/reader.json` configures the read-only ClickHouse account. The
current query checks the retained worker completion before reading the
warehouse receipt.

## Earlier FEC structured-data profiling

The first structured batch used the FEC's [2023–2024 committee-to-candidate
transactions](https://www.fec.gov/campaign-finance-data/contributions-committees-candidates-file-description/),
[committee master](https://www.fec.gov/campaign-finance-data/committee-master-file-description/),
and [candidate master](https://www.fec.gov/campaign-finance-data/candidate-master-file-description/).
Each archive and its official positional header was uploaded and read back
through verified MinIO ingress. The transaction archive was 24,678,487 bytes.
The normal Vhttp binding caps the response body at 16 MiB, so this proof used
operator upload. An acquisition binding for this source needs bounded archive
streaming and an approved redirect destination.

The [ClickHouse tables](../../sact/runners/vwriter/examples/fec-committee-transactions/schema.sql)
loaded 703,163 transaction rows, 20,937 committees, and 9,796 candidates in an
isolated database. The loader split each unheaded file on pipes and read its
column order from the preserved header. It retained source archive SHA-256,
one-based member line number, and exact FEC record ID, along with signed integer
cents and nullable dates. The member for the transaction rows is `itpas2.txt`.
One joined row was checked against its exact source line. Replaying a 25,000-row
batch left the same 703,163 distinct records in the `FINAL` query.

All transaction filing-committee IDs joined to the committee master. The
transaction file had 1,728 rows without a candidate ID and 8,903 more whose
candidate ID did not join to the candidate master snapshot. The loader kept those
rows, as well as amendment and memo codes. These are reported records. A later
fact blueprint or aggregate must state how it handles amendments, memo items,
and independent expenditures.

Snoop recorded the row count after each successful ClickHouse batch commit.
An independent read while the load was active saw 25,000 committed rows. A
new CLI process replayed the terminal count of 703,163 after verification.
Proof receipts are under `.local-k3s/fec/2024-proof-20261115/`.

The next product slice is a read-only Wallace run-status tool. Resolve a run in
the active workspace through VAPI before reading its progress. Return the latest
stage, committed count, last event time, and terminal outcome when available.
Keep the worker responsible for batch retries and progress emission. The
Snoop progress producer in the profiling proof used an operator harness.

## Acceptance

```sh
python3 -m unittest discover -s scripts -p 'test_bulk_reports.py' -v
python3 scripts/check-code-maps.py
```

Offline tests cover invalid-batch rejection before remote writes, distinct
attribution for duplicate bytes, lost-response recovery without a new job,
retained originals, tampered text, blank extraction and metadata conflicts.
A real acceptance run must additionally ingest multiple public reports, verify
page/source identity, replay without changed source/artifact/job counts, export
matching pages, and inspect a real Wallace answer with traceable citations.
Keep dated proof records outside this architecture guide.
