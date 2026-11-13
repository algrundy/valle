# Search Texas filing pages and ask Wallace

1. Start the local stack with `./run-valle.sh`. In Vux, open an Investigation workspace.
2. Open **Pipeline draft → Start from template → Texas campaign-finance filing**. Deploy it and wait for it to be healthy.
3. Open **Inputs** and fetch `ScrubbedReport_101035303.PDF` and `ScrubbedReport_101040189.PDF` one at a time. Wait for each result to complete.
4. Open **Sources → Page text**. Search for `contribution balance`. The optional **Filing ID** field narrows results to one filing. Open page 2 of each filing and use **Attach page** to link it to your hypothesis.
5. From the hypothesis, select **Ask Wallace**. Ask whether the February 21 balance was lower than the January 22 balance and request both page citations.
6. To reuse a query, open **Saved searches → Draft from open result**. Give the Valang search block a name, save it, and run it from the same panel. You can ask Wallace to list the saved searches or run one by name.

The Texas proof found **$612,268.31** for the period ending January 22,
2026, and **$569,675.55** for the period ending February 21, 2026. The
later balance was **$42,592.76 lower**. Both amounts are on page 2.
Wallace used the typed amounts and returned the exact page citations.

## Storage and scope

- The ordinary completed run result read indexes the verified Texas extraction.
  Open **Runs** and view an older result once to index it. The current intake
  indexes the Texas Ethics Commission PDF path. An unattended completion
  subscriber and other source adapters are future work.
- Vapi obtains the filing ID from the capture's final URL and checks that the
  capture and extraction agree on the source SHA-256. It also checks the WARC
  payload digest when the deployment requires archival capture.
- Vapi stores the Tantivy index and saved Valang sources under
  `VAPI_PAGE_INDEX_DIR`. The local launcher uses `.local-k3s/page-search/index`.
  Saved searches are stored per workspace and filter the indexed results by
  the exact deployment world named in Valang. The API returns standard page
  hits with citations.
- Vux starts the read-only Wallace adapter with the active workspace supplied
  by the desktop process. The model gets the page search, page open, and saved
  search tools without a workspace argument. Vux supplies recent chat context
  to each scoped OpenClaw turn.
- The typed page balance is a preview produced by applying the
  `tec-coh-contribution-balance` rule to the verified extraction and capture.
  It carries integer USD cents, the reporting period end, and the page
  citation. The workspace page path does not write or read fact-ledger assertions.
- The general page snippet is search context. For Texas balances, use the
  typed amount or open the full page to read the stacked form label and value.

## Reproduce the checks

- `cargo test -p vapi -p wallace --lib --tests`
- With the local dev stack running, source `.local-k3s/composer/vapi.env`
  with exported variables and run `cargo test -p vapi --test page_search_live -- --ignored`.
  This verifies indexing through the result read, rejected filing IDs, replay,
  page citations, typed amounts, workspace and world isolation, and opening a
  fresh Vapi API instance on the same index and saved search files.
- Build Vux with the local Vapi URL, then run `scripts/page-search-ui-check.cjs`
  with Electron and a fresh profile. Set `VUX_CHECK_WALLACE=1` to check the live
  local model response from H-001. The script prints the disposable workspace ID
  so you can retire its deployment with Valled.

The desktop proof ran in a fresh workspace on November 13, 2026. After an
actual Vapi restart, Wallace ran the saved search and returned the original
typed balance and citation. The same search ID in an empty workspace returned
`not_found`.
