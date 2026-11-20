# Investigation checkpoint

Follow [the Texas page search workflow](page-search-happy-path.md) to deploy
from Vux, fetch the filings, attach page evidence, and ask Wallace.

Both filings were archived and extracted through the deployed Vux pipeline.
Opted-in page indexing completed with Vux closed. Wallace found and opened the
exact cited page from the active workspace, including from **H‑001 → Ask
Wallace**. Replay and a VAPI restart preserved the citations.

The Texas blueprint has also recorded `reported_contribution_balance`
assertions in `local/texas-facts` through explicit Valled admission. The
Vux pipeline's page search exposes a typed preview. Automatic fact admission
from that pipeline and Wallace lookup of its workspace ledger assertion still
need a proof. See the [fact service guide](fact-service.md).

## Acquisition path and capture gap

New Texas template deployments require the archived target binding.
[Vhttp handles HTTP jobs and Vbrowser runs Playwright](../../sact/services/node/README.md).
For Texas, Vhttp fetches through Vproxy's TLS listener and sends the selected
bytes to Vproxy staging. Vnet verifies the bytes and commits the WARC and
capture index in MinIO. Vhttp reads back the committed receipt and matching
bytes before it publishes `document.pdf`. Valle routes the typed PDF to
Vextract under the same execution ID. The capture record keeps the WARC
receipt, which Vux shows in the run result.

Filing `101040189` ran headless and from Vux. The WARC payload matched
the original PDF byte for byte, and page 2 showed $569,675.55. The same
scheduled request returned the original job. Redelivery of the completed
Vhttp result left one Vroster dispatch and one Vextract result. A fixture
test stopped Vnet after one successful capture, verified that a fresh
acquisition could not release a PDF while the archive was unavailable,
then restarted Vnet and recovered the pending bytes without a second fetch.

The next acquisition unit is Vbrowser. Prove a controlled HTTPS download
through Vproxy with end-to-end TLS and stage the selected response or file
for the same archive gate. Preserve rendered HTML separately as a derived
artifact. Vdupe's [direct capture stack](../crates/vcapture/README.md) can
remain a reference while we decide whether shared revisit scheduling is
needed. Measure the archive with a representative PDF batch before scaling.
The runner-facing tunnels still need per-target concurrency and rate limits.

## Pick up here

1. **Wallace on modest hardware.** Give Wallace an exact lookup for the active
   workspace's stored Texas balance assertion. Use the typed amount and date,
   open the evidence by citation, and prove the complete answer from H‑001.
   Test a missing assertion and an unavailable backend.
2. **ClickHouse operations on a real corpus.** Use a bounded Texas batch with
   repeat filers and amendments to prove a typed projection and a bounded
   filing or date-range query. Preserve links to the source and definition
   revision. Check replay and workspace isolation before exposing the query
   to Wallace. The resident assertion ledger currently lives in PostgreSQL.
   See [bulk reports](bulk-reports.md) and the [fact service](fact-service.md).
3. **Evidence presentation.** Show the two balances side by side with dates,
   filing IDs, the exact lines, and links to the original pages. Give Vux and
   Wallace the same references. Do broader visual polish after trying that
   view on several investigations.
4. **A path without Wallace.** Keep pipeline runs, search, page inspection,
   and hypothesis building available through Vux when Wallace is off. Decide
   on a separate distribution or hosted model after seeing where people need
   help getting started.

The open-source readiness test is whether a first-time user can start with a
clean workspace, reproduce the Texas answer, and share citations another
person can verify. Keep the core usable locally. Hosting, setup, or support
can be ways to sustain the work as people start using it.

## Security review

Start with the paths Wallace and Vux use today. Trace workspace identity from
the desktop through MCP and VAPI to the ledger, search index, and evidence.
Check query and result limits, read-only database permissions, and how source
text reaches the model. Then review Valled's pinned resources, Vworker's
execution authority, and Vproxy's outbound policy. Record each confirmed
finding with the relevant code and a defensive regression check. The
[acquisition and security backlog](../todo.md) is historical context to verify
against current code.
