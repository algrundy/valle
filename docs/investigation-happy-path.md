# Investigation happy path

Start in a fresh Vux workspace, fetch two public filings, and build a hypothesis
with evidence you can reopen. The next milestone is for someone new to Valle to
reproduce that investigation and get a cited answer from Wallace on modest
hardware.

## Run the Texas investigation in Vux

Use the prepared local k3s stack and [Valle launcher](../run-valle.sh). The
[launcher setup](wallace-mcp.md#start-valle-vux-and-wallace-together) covers
prerequisites. The Texas template also requires the [Texas archive setup](../scripts/texas-archive-dev.py).
Create a new **Investigation** workspace for a clean run.

1. Open **Pipeline draft → Start from template → Texas campaign-finance
   filing**. The graph should show **Vhttp → Vextract**. Vhttp fetches and
   preserves the original PDF through Vproxy and Vnet before Vextract
   produces page-addressed text.
2. **Save** any changes, **Validate**, and click **Deploy**. Wait for
   **active · healthy**, then click **Open inputs**.
3. In **Hypotheses → New hypothesis**, use **Texas reported contribution
   balance** as the title. In **Overview → Claim / question**, enter
   “Did filer 00019652 report a lower contribution balance on February 21,
   2026 than on January 22, 2026?”
4. Return to the pipeline. Under **Target path**, choose a filing from the
   table below and click **Fetch target in this pipeline**. Wait for
   **completed** and check **WARC committed** for the archive reference.
   Page 1 identifies the filer and
   reporting period. Page 2 contains the reported balance.
5. On **Page 2**, choose the hypothesis and click **Attach page**. Do this for
   each result before fetching the next filing. Reopen both entries under
   **Hypotheses → Evidence** and classify them after reviewing the text.

| Target path ends in | Reporting period | Reported contribution balance on page 2 |
| --- | --- | ---: |
| `ScrubbedReport_101035303.PDF` | Jan 1–22, 2026 | $612,268.31 |
| `ScrubbedReport_101040189.PDF` | Jan 23–Feb 21, 2026 | $569,675.55 |

The reported balance fell by **$42,592.76**. Explaining the change would
require contribution, expenditure, and amendment records.

Both filings have run through the deployed Vux pipeline. Both page‑2
attachments were reopened after a Vux reload in a test workspace. Vux saves the
hypothesis, citation, and extracted text preview in the local workspace.

The Texas fact blueprint has also recorded `reported_contribution_balance`
assertions in `local/texas-facts` through explicit Valled admission. Automatic
fact admission from this Vux pipeline is still open. The current Wallace
launcher uses `facts-lab`, and Wallace still needs access to the selected
hypothesis and its evidence. See the
[Vux investigation guide](../../vux/docs/investigation-workflow.md) and the
[Valle fact service guide](fact-service.md).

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

1. **Wallace on modest hardware.** Start with one 15–20 minute unit. Pass the
   selected hypothesis and its linked page references from Vux into **Ask
   Wallace** using the current workspace. Prove that Wallace receives the
   question and both citations through that entry point. Then test whether a
   small local model can retrieve both balances, report the difference, and
   cite the two pages. Use deterministic lookup and arithmetic where possible.
   With one attachment missing or retrieval unavailable, Wallace should name
   the missing evidence or the failed lookup.
2. **A corpus that exercises the database.** Add a bounded Texas batch with
   repeat filers, amendments, and similar names. Use it to test exact filing
   lookup, workspace-scoped page search, date filters, and reopening the
   original evidence. Replay a batch and check that identities and counts stay
   stable. Try the same operations on Ohio or Wisconsin once they work on
   Texas. See [bulk report ingestion](bulk-reports.md).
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
