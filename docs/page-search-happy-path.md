# Search Texas filing pages and ask Wallace

1. Start the local stack with `./run-valle.sh`. In Vux, open an Investigation workspace.
2. Open **Pipeline draft → Start from template → Texas campaign-finance filing**. Deploy it and wait for it to be healthy. The template opts Vextract's `document-text-v1` output into page indexing.
3. Open **Inputs** and fetch `ScrubbedReport_101035303.PDF` and `ScrubbedReport_101040189.PDF`. Pages become searchable after the extraction and index commit, even with Vux closed.
4. Open **Sources → Page text**. Search for `contribution balance`. The optional **Filing ID** field narrows results to one filing. Open page 2 of each filing and use **Attach page** to link it to your hypothesis.
5. From the hypothesis, select **Ask Wallace**. Ask whether the February 21 balance was lower than the January 22 balance and request both page citations.
6. To reuse a query, open **Saved searches → Draft from open result**. Give the Valang search block a name, save it, and run it from the same panel. You can ask Wallace to list the saved searches or run one by name.

The Texas proof found **$612,268.31** for the period ending January 22,
2026, and **$569,675.55** for the period ending February 21, 2026. The
later balance was **$42,592.76 lower**. Both amounts are on page 2.
Wallace used the typed amounts and returned the exact page citations.

## Deployments, runs, and saved drafts

Open **Deployments** and select a pipeline to see the routes pinned in its
runtime plan, runner health, and job admissions. The count and last-admission
time come from Valled's dispatch records. **View runs** opens the deployment's
recent PDF and target-fetch admissions, including work scheduled outside Vux.

Use **New draft** or open an entry under **Saved drafts**. The builder's
**Save** button stores the drawing and layout as a revision independently of
deployment. **Stop deployment → Confirm stop** requests teardown in local
operator mode. Valle removes the runners and keeps the saved revision. The
run receipt stays in **Runs** and its result can be opened while the result
messages and output objects are retained.

### Run a target through Wallace

Deploy the current **Texas campaign-finance filing** template in **Dev** and
wait until it is healthy. The template pins the `tec-efile-archive` connection
so Vhttp uses Vproxy and Vnet commits a WARC record. Earlier deployment
revisions pinned to the direct `tec-efile` connection need a new archive-backed
revision under the current proxy-only network policy.

Ask Wallace to fetch filing `101035303` through the saved pipeline by name.
Its admission receipt identifies the job and execution. Open that execution in
**Runs** to see terminal status, the WARC receipt, the preserved PDF, and the
extracted pages. Repeating the same path on the same deployment reuses the
same job. A terminal worker failure appears as **Failed** in Runs.

The November 15 proof is in
`.local-k3s/fec/wallace-run-pipeline-proof-20261115/follow-up/`.

## Storage and scope

- Vroster queues a page-index request for each completed output opted in by
  the deployed plan. Vapi's durable `vapi-page-index` consumer commits to
  Tantivy before acknowledging the request. Run-result reads leave the index
  alone. Deployments that omit the option stay out of the index, including
  when the explicit indexing RPC is called.
- The current intake supports the Texas Ethics Commission PDF path. Opted-in
  deployments need a Vworker build that understands `WorkflowPlan.page_index`.
  The local Valled default now points to the verified image by digest. A fresh
  Vux deployment inherited that image and Wallace opened the indexed page
  without a per-deployment override. Existing deployments keep their pinned
  images. The rollout and verification receipts are under
  `.local-k3s/page-search/default-vworker-proof-20261113/`.
- To update the local worker default, change only `VALLE_WORKER_IMAGE` in the
  live `valle-valled-env` ConfigMap and restart `deployment/valle-valled`.
  Reapplying the generated control manifest resets the local service and
  resource settings. Check the worker image before scheduling because the same
  path and deployment replay the original admission.
- Vapi obtains the filing ID from the capture's final URL and checks that the
  capture and extraction agree on the source SHA-256. It also checks the WARC
  payload digest when the deployment requires archival capture.
- Vapi stores the Tantivy index and saved Valang sources under
  `VAPI_PAGE_INDEX_DIR`. The local launcher uses `.local-k3s/page-search/index`.
  Saved searches are stored per workspace and filter the indexed results by
  the exact deployment world named in Valang. The API returns standard page
  hits with citations.
- Vux starts Wallace with the active workspace supplied by the desktop
  process. Tools derive their workspace from that configuration. Vux supplies
  recent chat context to each scoped OpenClaw turn.
- The typed page balance is a preview produced by applying the
  `tec-coh-contribution-balance` rule to the verified extraction and capture.
  It carries integer USD cents, the reporting period end, and the page
  citation. The workspace page path does not write or read fact-ledger assertions.
- The general page snippet is search context. For Texas balances, use the
  typed amount or open the full page to read the stacked form label and value.

## Verify automatic indexing through Wallace

1. Deploy a disposable Texas pipeline from Vux and create H‑001. Wait for
   healthy runners with a compatible Vworker image, then close Vux.
2. Use `ExecutionService.ScheduleTarget` with the deployment's workspace,
   world, ID, and exact allowed filing path. Wait for two published
   `.page-index` entries in Vroster's `vroster_workflow_outbox` and for the
   durable consumer on `VALLE_PAGE_INDEX` to acknowledge them.
3. Before calling `GetExecutionResult`, point the local Wallace adapter at
   the disposable workspace. Call `valle_search_pages` for each filing with
   `contribution balance`, then pass the hit's filing, artifact, and page to
   `valle_open_page`. Expect page 2 and matching evidence references. An empty
   workspace should return zero hits.
4. For the control, deploy the same pipeline in a separate workspace with
   `page_index` removed from the Vextract symbol. Fetch the same filing and
   confirm that it archives and extracts successfully. Searching the control
   workspace should still return zero hits after reading the completed result.
5. Reopen Vux, select **H‑001 → Ask Wallace**, and ask it to find the balance
   for filing 101040189, open the page, and cite it. Record the tool receipt
   and citation. Retire the disposable deployments after the replay check.

The November 13, 2026 proof found both page‑2 hits before any result read.
The H‑001 response used `valle_search_pages` and `valle_open_page` and cited
`pdf:sha256:d49d14f55fdc826461c0fc62cf0af21520dec49393425854906943d6f63458b3#page=2`
for **$569,675.55**. The opted-out filing produced an archived, completed
extraction and zero hits. Two replayed messages were acknowledged with
identical hits, and a Vapi service restart returned those same hits.
Proof files and retirement receipts are under
`.local-k3s/page-search/automatic-wallace-proof-20261113/`.

## Regression tests

- `cargo test -p vsearch -p vapi -p vroster -p wallace --lib --tests`
- While the opted-in proof deployment is active, export the settings from
  `.local-k3s/composer/vapi.env`. Save the two published page-index outbox
  envelopes as JSON Lines and set `VALLE_PAGE_INDEX_REQUESTS` to that file.
  Run `cargo test -p vapi --test page_search_live -- --ignored`. The test calls
  the consumer handler with the recorded requests on a temporary index. It
  checks swapped-capture rejection, replay, exact page opens, workspace
  isolation, and saved search and index reopen.
- The existing Vux `scripts/page-search-ui-check.cjs` still checks the
  interactive flow with the run open. Use the procedure above to prove the
  index is populated independently of any result read.
