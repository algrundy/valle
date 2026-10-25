# C.H. Robinson investigation — first working slice

The [source map](CH-ROBINSON-SOURCE-MAP.md) lists the documents, official data, and search channels for this investigation, with a small first packet to collect before adding connectors.

## Current checkpoint (9 October 2026, evening)

**The complaint has run through deployed services.** On the local k3s development stack, the original PDF stored in Vux (SHA-256 `bafa91f9…035f4e`) went through development ingress into Valle's MinIO, one `valled schedule`, a Vworker + Vextract pod, Vroster, and a Vworker + Vprose pod. Both outputs are committed and verified, and Vux shows the resulting mentions with a link to the original PDF page. Runbook: [`crates/valled/examples/ch-robinson/README.md`](crates/valled/examples/ch-robinson/README.md); one script: `scripts/ch-robinson-dev.sh setup | run | status | down`.

What passed (deployment `01a122c0-6f8b-79f2-9d15-d72f917c6c50`, execution `chr-exec-20261009T222033Z`, trace `chr-trace-20261009T222033Z`):

- Two Ready pods, each Vworker + native service (Vextract with Poppler; Vprose with spaCy `en_core_web_sm` 3.8.0), digest-pinned images, sealed MinIO credentials opened by the init container. The rendered service configurations validate against the schemas their descriptors pin.
- Development ingress (`valled dev-ingress upload`) checked the Vux original's SHA-256, wrote it create-only under a BLAKE3 key, read it back and re-hashed it. That gave one scheduled job, `01a122c0-f459-…`.
- Vextract committed `document-text-v1` (BLAKE3 `57969eaf…ead062`, 144,434 bytes): 66 pages, NFC text, a Unicode code-point page map covering all 129,915 characters, one `pdf:sha256:…#page=N` evidence ref per page, and a pointer to the immutable PDF.
- Vroster, running on the plan exported read-only from the active deployment (`valled workflow-plan`), recorded the Vextract receipt and catalog row and relayed one `text-to-prose` job. It then recorded Vprose's terminal receipt: 2 receipts, 1 published dispatch, 2 catalog rows.
- Vprose committed `prose-observations-v1` (SHA-256 `f3d1129c…1fb603`): 966 mentions and 1,119 co-mention pairs, `proposals: []`. The pattern set was pinned by the deployment (`pinned_by: binding`, BLAKE3 `600c8d27…`), and its bytes were verified on the run. In ¶258 on PDF page 49, `USDOT 4005857` and `USDOT 3487141` are `identifier_pattern` **mentions** with review-context spans.
- `run` fetched both objects from MinIO and verified them against the digests Vroster recorded.
- Rerunning with the same idempotency key returned the same dispatch and execution. Valled now records an idempotency row for every scheduled job. There was still 1 job, 2 receipts, 2 catalog rows, and one blob plus one receipt per stage in MinIO.
- Vux imported the run, re-verified the observation bytes, and shows them read-only, labeled as unreviewed observations with 0 reviewed claims. In the real desktop app (`vux/scripts/valle-run-ui-check.cjs`, disposable profile), the check selected `USDOT 4005857`, saw its label, surface text, method (`identifier pattern "usdot"`), context and run IDs, and **Open PDF page 49** showed the original at 49/66. After a restart the run was still inspectable. The run is also imported into the real Vux profile.
- On a scanned (no text layer) page, the deployed Vextract failed explicitly with `422 ocr_required` ("1 of 2 pages have no text layer (pages 2)"), and Vworker dead-lettered that job.

Fixes this needed: Vextract had no PDF path. Vextract rejected Vworker's public identity (`valle:public`, which contains `:`). Neither service reported `deployment_id` in `/v1/info` for Vworker's handshake. Vprose required a second job input, which a route cannot carry. Vroster shared Valled's sqlx migration table, so it now has its own `vroster` database. Ordinary `valled schedule` was not idempotent. Host port-forwards died without restarting. `sudo` was unavailable for `k3s ctr import`, so images go through a `localhost:5000` registry.

Still open from this slice:

- Failure visibility: Valle's `jobs.status` stays `queued` after a dead-letter, and `run` detects failure only by timeout (it saves logs and names the stage). Surface Vworker dead letters per execution.
- Vroster runs on the host and must be pointed at a re-exported plan after every redeploy; Vux imports from a run export rather than reading Valle directly.
- Vux can now send its stored PDF to VAPI, save a verified `document.pdf` reference, and schedule it into the deployed complaint world. Run-result retrieval still uses the operator script and import; Vwriter is not in this path.
- Ten DB-backed Valled tests fail independently of this work: the `runtime_events_test` fixture has a 62-character digest, and `reconcile_test::undeploy_phased_lifecycle_and_failure_retry` also fails on untouched `HEAD`.

There are still no candidate claims or accepted facts. A mention is not a claim and not an entity match.

### Next session: make this a normal Vux workflow

Use the deployed complaint world as the first target. A native-service catalog and builder-driven deployment can follow; neither is needed to make **Process document** work.

- [ ] Commit the tested Sact and Vux changes from this slice so the working deployment and desktop viewer have a recoverable baseline.
- [x] Replace development ingress for this PDF path: Vux's **Send PDF to Valle** action calls VAPI, which verifies the original SHA-256, stores the bytes create-only, reads them back, and returns a typed immutable `document.pdf` reference. The original remains local. This first endpoint is limited to 16 MiB and loopback VAPI; the old multipart-shaped calls fail explicitly instead of reporting a fake success. Verified against the deployed complaint input and after restarting Vux.
- [x] Add **Process in complaint pipeline** to the Vux document pane and builder input panel. Vux re-verifies/uploads the original through VAPI, then VAPI schedules `vextract` on the active complaint world with the typed reference and a stable idempotency key. Replaying the complaint returned the existing execution and created no duplicate work. This is a loopback development route; the builder's current drawing is still a separate deployment. Keep `scripts/ch-robinson-dev.sh` as the result-export and diagnostic path until automatic retrieval lands.
- [ ] Give Vux one run-status read path keyed by execution ID: admitted, extracting, prose, completed, or failed, with deployment/trace IDs and a safe error code. Reconcile Vworker dead letters so an `ocr_required` failure appears promptly instead of leaving `jobs.status` at `queued` until the script times out.
- [ ] On completion, resolve Vroster's catalog references, verify the output bytes against their recorded digests, and show the observations in the existing pane automatically. Persist the run and verified result locally so they remain visible after restarting Vux; remove the need to import `run.json` for the normal path.
- [ ] Test the whole loop from a newly imported PDF in Vux: one click reaches page-linked mentions; restart preserves them; a second click makes no duplicate work; a scanned-page fixture shows a useful `ocr_required` failure and retry path. Only then continue with the ¶258 candidate and historical FMCSA record below.

### Next visible result, in order

- [x] Put the complaint's original bytes in Vux and make its docket metadata searchable.
- [x] Extract bounded, page-addressable text from the stored PDF locally. Keep the PDF and derived text separate; open the exact page in Vux. Sact's Vextract now does this in a deployed image (Poppler text layer, no OCR).
- [x] Feed page-backed canonical text and a versioned pattern artifact to Vprose from a real deployment; show model, pattern, identifier and review-context spans in Vux. A mention is not a claim or an entity match. (Deployed k3s run above; Vextract emits the text, Vprose's pattern set is pinned by the deployment.)
- [ ] Produce one attributed candidate from the complaint around ¶258: speaker = plaintiffs, stance = allegation, exact span, and unresolved carrier identifiers until checked. Record a review decision, not a confidence score for truth.
- [ ] Import one historical FMCSA authority record for the two Tutash entities. Compare its dated agency statement with the complaint's allegation in a local table, with both originals one click away.
- [ ] Persist the candidate, review decision, query, and run events locally. Reopen Vux and confirm they survive. Then use this same packet for a remote Vroster/Vwriter/Vreader test.

The detailed sections below are backlog and acceptance context, not prerequisites for the first local result. The [source map](CH-ROBINSON-SOURCE-MAP.md) owns the broader research list; [Vux's workflow](../vux/docs/investigation-workflow.md) owns the local project direction.

Vextract, Vner, Vtransform, Vwriter, and Vreader already have Sact service crates. Vprose now has a Python native-service implementation for deterministic observations, spaCy NER and separate versioned pattern artifacts. Both now run in a live MinIO/Vworker deployment (checkpoint above). Vextract handles bounded text/HTML/CSV/TSV recipes plus PDF text layers into `document-text-v1`; that is the Vextract-to-Vprose handoff, routed by Vroster. Vux's local `pdftotext` derivation remains a separate, local preview. Vner remains a pinned ONNX implementation and is not in this world. Vtransform is still a scaffold: its native invocation returns `501 not_implemented`, so it cannot yet produce CH Robinson candidate claims.

Vux's live composition builder now asks VAPI for running deployments in its space, shows revisions and runner health, and prevents deploying a world that is already active. VAPI/Valled enforce the same guard atomically across clients. The desktop workbench links to the CH Robinson live builder; its existing pipeline pane remains a labeled simulation. VAPI's catalog currently projects VGate's signed WASM component releases, while these Sact services are native containers. They need a real native-service catalog/deployment descriptor path before the builder can place them; inventing WASM releases for them would be misleading. For now the CH Robinson world is submitted by `scripts/ch-robinson-dev.sh` with descriptors from `VALLED_NATIVE_SERVICE_DESCRIPTORS_JSON`, not from the builder. The extraction-to-mentions half of the pipeline is deployed; the next service slice is a working review/proposal path (attributed candidate, review decision) on top of these observations.

1 October 2026. This replaces YZY as the first investigation to make visible in Vux; the YZY plan remains a later test case. The subject is the civil case *Stevens Trucking Co. et al. v. C.H. Robinson et al.*, E.D. Tex. 2:26-cv-00869, filed 23 September 2026. The complaint alleges misconduct; the defendants' responses are separate sources. This project records what each source says and what independent records support. It does not turn an allegation, an NER match, or a current carrier snapshot into proof of historical conduct.

## First button-to-result demo

Import one public case document and one public carrier record into a local Vux investigation. Press **Extract sample**. See source text, entity mentions, candidate claims, errors, and a run timeline. Accept or reject one candidate. Query it in a table/map, open its exact source location, and reopen the investigation after restarting Vux. The UI must distinguish **alleged by plaintiff**, **denied by defendant**, **recorded by agency**, and **analyst assessment**.

The six-item path above replaces the older broad collection checklist. The complaint is already in Vux's durable local Inbox. Start with one historical carrier record and one manually checked statement before expanding to the company response and additional carriers in the [source map](CH-ROBINSON-SOURCE-MAP.md). The Rust sidecar and DuckDB store in [Vux's workflow](../vux/docs/investigation-workflow.md) remain future architecture, not a blocker for seeing this first source.

## Extraction and transforms

- [x] Reuse Sact's Vextract for bounded CSV, HTML, Markdown and text. Add only the document format needed by the selected case source: PDF text-layer extraction (`document-text-v1`) with page numbers and code-point spans is deployed; scanned pages fail with `ocr_required`. OCR remains a separate, unbuilt fallback. The original bytes stay immutable; the text is a derived object.
- [x] Port the earlier ONNX NER path into Sact's Vner with a pinned, Apache-2.0 DistilBERT model and a text-segments-in/mentions-out contract. Its local sample exercises actual inference. NER finds mentions; it does not establish entity identity or whether a claim is true.
- [ ] Measure Vner's CPU throughput and accuracy on the selected CH Robinson documents, including the way it handles freight-company names.
- [ ] Add configurable transforms for this corpus: normalize organization names, dates, USDOT/MC identifiers, case citations, and exact amounts; map extracted fields/text patterns to candidate relations. Version each transform and retain its input, output, diagnostics, and source span. Keep case-specific rules in recipes/config rather than new components.
- [ ] Add a small entity-resolution step: link mentions to candidate organizations/carriers by authoritative identifiers first, surface names second. Show ambiguous matches for review. Preserve the original mention even when its identity is unresolved.
- [ ] Produce candidate claims with `asserted_by`, stance/type (allegation, denial, agency record, analyst inference), subject, predicate, object/value, relevant event date, and source span. A sentence about a carrier is not yet a fact about that carrier.

## Durable data and confidence

- [ ] Pick one canonical fact/candidate schema before writing. `valle/sql/newsch/facts.sql` matches `valle/crates/core/src/facts.rs`; the older `valle/sql/schema/006_facts.sql` has a different shape and even a duplicate `artifact_id`. Reconcile or retire the old schema so services cannot silently write incompatible rows.
- [ ] Store immutable source artifacts, derived documents/text, mentions, candidate claims, review decisions, accepted facts, and run events with stable IDs. Make source/version and transform/model revision part of derivation identity so replay is idempotent and a corrected interpretation does not erase history.
- [ ] Separate scores: extraction/model confidence, entity-match confidence, and analyst assessment of a claim. Do not use one percentage as “probability the lawsuit is true.” `OBSERVED_CONFIDENCE = 1.0` means a source was read faithfully, not that its assertion is verified. A direct quote can have high extraction confidence and remain a disputed allegation.
- [ ] Record `observed_at` (when we saw a source), the source's publication/filing date, and the claim's alleged event period separately. Preserve unknown dates. Never use today's FMCSA status as proof of status when a past load moved.
- [ ] Implement the smallest write path: durable local DuckDB writes through one Vux sidecar, plus a bounded remote batch path into ClickHouse when connected. Vwriter currently has MinIO uploads, but its ClickHouse/PostgreSQL batch adapters and replay reconciliation are still TODO. Keep credentials and destinations in service bindings.
- [ ] Expand Vreader's code-owned queries beyond `facts-for-address-v1`: source by ID, mentions/candidates by document, claims by entity, bounded neighbor page, and provenance by claim/fact ID. Parameterize values and bound rows. PostgreSQL can hold operational/review state; ClickHouse is the analytical fact/claim projection. Do not force Vux's local DuckDB project through Vreader.

## Review and visible workflow

- [ ] Show source beside extracted spans and candidate claims. Allow accept, reject, relabel, and link/unlink entity; save reviewer, time, rationale, and prior version. Never make an unreviewed NER edge look established on the graph.
- [ ] Add a query/result view for one organization or carrier with filters for source, stance, date, review state, and confidence type. Table and spatial graph should page results/neighbors and open a provenance panel with the exact document/page/span and derivation run.
- [ ] Feed each local or remote stage into a run timeline: admitted, text extracted, NER, transform, candidate produced, review, write, read. Failures need a durable stage, safe error code, and retry path; use Snoop for the distributed path. The user should see where an item stopped.
- [ ] Add a small public-source write-up view/export only after the source links and disputed-claim labels work. Separate what a filing alleges, what a company says, what a government record reports, and what the investigation infers.

## Demo acceptance

- [ ] One click processes the small public-source set with a visible success/failure timeline.
- [ ] At least one claim and one rebuttal are queryable as different assertions; each opens its original source location.
- [ ] One agency record joins to a carrier through a documented identifier, or the UI clearly shows why the match is uncertain.
- [ ] Restart Vux: sources, decisions, query, and map state remain. Re-run the same input: no duplicate source or candidate rows.
- [ ] Document the gaps: public FMCSA data can test parts of the narrative, but cannot by itself prove which carrier hauled a particular brokered load, what a broker knew, or historical status at that moment.

The broader page-capture and upload work remains in [Valle's acquisition TODO](todo.md). Additional sources and research questions remain in the [source map](CH-ROBINSON-SOURCE-MAP.md); they should enter this working list only when the first packet needs them.

Sources to begin with: [federal docket](https://dockets.justia.com/docket/texas/txedce/2%3A2026cv00869/249579), [FMCSA open data](https://www.fmcsa.dot.gov/registration/fmcsa-data-dissemination-program), [SAFER snapshot limits](https://safer.fmcsa.dot.gov/FAQ.aspx), and [reporting containing C.H. Robinson's response](https://theloadstar.com/ch-robinson-rejects-racketeering-claims-and-confirms-super-ego-carriers-exit/). Use the original court filing and company statement as sources when obtained; the linked reporting is a lead.
