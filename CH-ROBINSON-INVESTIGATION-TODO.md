# C.H. Robinson investigation — first working slice

The [source map](CH-ROBINSON-SOURCE-MAP.md) lists the documents, official data, and search channels for this investigation, with a small first packet to collect before adding connectors.

## Current checkpoint (8 October 2026)

Vroster is past the routing scaffold: it subscribes to completed worker results, validates them against a pinned workflow plan, records receipts and output references in PostgreSQL, and relays next jobs through a durable outbox. A live CH Robinson run through the complete service chain has **not** been demonstrated. Vroster itself is not a prerequisite for the first local result in Vux.

The original 66-page complaint is now in Vux's local object store as SHA-256 `bafa91f91c16614dbf22f431f4e7c7617b334ac9205db7bfec526fda3e035f4e`. Vux opens the real PDF and stores its title, docket number, and filing date beside the immutable original. Its original download URL and retrieval time remain unknown; the 8 October Vux import time is a different event. Local search indexes metadata, not PDF body text. There are no extracted claims or accepted facts yet.

### Next visible result, in order

- [x] Put the complaint's original bytes in Vux and make its docket metadata searchable.
- [ ] Extract bounded, page-addressable text from the stored PDF. Keep the PDF and derived text separate; open the exact page in Vux.
- [ ] Feed page-backed canonical text and a versioned pattern artifact to Vprose from a real deployment; show model, pattern, identifier and review-context spans in Vux. A mention is not a claim or an entity match.
- [ ] Produce one attributed candidate from the complaint around ¶258: speaker = plaintiffs, stance = allegation, exact span, and unresolved carrier identifiers until checked. Record a review decision, not a confidence score for truth.
- [ ] Import one historical FMCSA authority record for the two Tutash entities. Compare its dated agency statement with the complaint's allegation in a local table, with both originals one click away.
- [ ] Persist the candidate, review decision, query, and run events locally. Reopen Vux and confirm they survive. Then use this same packet for a remote Vroster/Vwriter/Vreader test.

The detailed sections below are backlog and acceptance context, not prerequisites for the first local result. The [source map](CH-ROBINSON-SOURCE-MAP.md) owns the broader research list; [Vux's workflow](../vux/docs/investigation-workflow.md) owns the local project direction.

Vextract, Vner, Vtransform, Vwriter, and Vreader already have Sact service crates. Vprose now has a Python native-service implementation for deterministic observations, spaCy NER and separate versioned pattern artifacts. A local complaint run yields exact page/context spans, but a live MinIO/Vworker deployment is unverified. Vextract handles bounded text/HTML/CSV/TSV, and Vner remains a pinned ONNX implementation. Vtransform is still a scaffold: its native invocation returns `501 not_implemented`, so it cannot yet produce CH Robinson candidate claims. Production PDF extraction and the Vextract-to-Vprose canonical-text handoff are missing.

Vux's live composition builder now asks VAPI for running deployments in its space, shows revisions and runner health, and prevents deploying a world that is already active. VAPI/Valled enforce the same guard atomically across clients. The desktop workbench links to the CH Robinson live builder; its existing pipeline pane remains a labeled simulation. VAPI's catalog currently projects VGate's signed WASM component releases, while these Sact services are native containers. They need a real native-service catalog/deployment descriptor path before the builder can place them; inventing WASM releases for them would be misleading. No complete investigation pipeline has been deployed. The next concrete service slice is a canonical-text adapter between PDF extraction and Vprose, followed by a working review/proposal path.

1 October 2026. This replaces YZY as the first investigation to make visible in Vux; the YZY plan remains a later test case. The subject is the civil case *Stevens Trucking Co. et al. v. C.H. Robinson et al.*, E.D. Tex. 2:26-cv-00869, filed 23 September 2026. The complaint alleges misconduct; the defendants' responses are separate sources. This project records what each source says and what independent records support. It does not turn an allegation, an NER match, or a current carrier snapshot into proof of historical conduct.

## First button-to-result demo

Import one public case document and one public carrier record into a local Vux investigation. Press **Extract sample**. See source text, entity mentions, candidate claims, errors, and a run timeline. Accept or reject one candidate. Query it in a table/map, open its exact source location, and reopen the investigation after restarting Vux. The UI must distinguish **alleged by plaintiff**, **denied by defendant**, **recorded by agency**, and **analyst assessment**.

The six-item path above replaces the older broad collection checklist. The complaint is already in Vux's durable local Inbox. Start with one historical carrier record and one manually checked statement before expanding to the company response and additional carriers in the [source map](CH-ROBINSON-SOURCE-MAP.md). The Rust sidecar and DuckDB store in [Vux's workflow](../vux/docs/investigation-workflow.md) remain future architecture, not a blocker for seeing this first source.

## Extraction and transforms

- [ ] Reuse Sact's Vextract for bounded CSV, HTML, Markdown and text. Add only the document format needed by the selected case source: likely PDF text/layout extraction, with page numbers and stable text spans; OCR is a separate fallback for scanned pages. Keep the original bytes immutable and keep normalized text as a derived object.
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
