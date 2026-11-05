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
