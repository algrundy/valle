# Resident fact service and definition deployment

Vtransform now executes declarative fact blueprints as a resident Sact service.
Valled owns definition registration, activation, deployment authority and per-job
revision selection. Vworker owns durable message delivery and native invocation.
The service owns semantic assertion validation and its PostgreSQL ledger.

The first supported input is the recorded `prose-observations-v1` document
output. A blueprint selects an array of rows, applies string-equality conditions,
maps subject/predicate/object, and resolves an evidence locator. An optional
keyed join brings the exact evidence record, including PDF page and span, into
the assertion. Missing required fields, ambiguous joins, digest failures and
limit violations fail the whole batch before any fact write.

Assertions are explicitly `unreviewed`. A document mentioning an identifier does
not establish ownership, misconduct or the truth of a statement in that document.
This is an append-only assertion contract, separate from the older ClickHouse
`Core::Fact` table-row projection. That legacy projection and Vreader's
`facts-for-address-v1` query are not automatically populated by this service.

## Definition lifecycle

The shared transform catalog supports two explicit definition formats:

- Schema 1 is the existing operator SQL definition. SQL execution remains a scaffold.
- Schema 2 contains either `fact_blueprint` or `label_mapping` and cannot
  contain SQL. The resident fact binding executes these declarative modes.

Use the existing operator CLI, against the controller's configured database:

```sh
valled transform register --tenant-id local --space-id facts-lab \
  --file ../sact/runners/vtransform/facts/document-mentions-usdot.json --activate
valled transform show --tenant-id local --space-id facts-lab \
  --transform-id document-mentions-usdot
valled transform activate --tenant-id local --space-id facts-lab \
  --transform-id document-mentions-usdot --revision 2
```

The exact registered file bytes are immutable and digest-verified. An existing
ID/revision cannot be replaced with different bytes. Activation moves a pointer;
it does not rebuild an image or redeploy the service. Jobs select a definition
ID, and Valled pins its revision and BLAKE3 digest atomically with scheduling.
Retries keep the original revision even after activation changes. The service
polls the namespace generation and can fetch an older pinned revision directly.

The example [world](../crates/valled/examples/fact-blueprints/document-facts.val)
configures a binding, definition namespace, input/output contracts, resource
aliases and limits. It carries no definition bytes, SQL or database credentials.

## Deployment and real proof

From the Valle root, with sibling Sact and the existing development stack:

```sh
python3 scripts/facts-dev.py images
python3 scripts/facts-dev.py deploy
python3 scripts/facts-dev.py prove
```

This is an explicit **operator path**. `images` builds the current locked Rust
sources and packages digest-pinned local images. The image startup check runs
as the non-root runtime user. It uses the existing local registry and cached
Debian base; this is workstation development packaging, not a portable release.

`deploy` provisions the separate `valle_fact_ledger` database, applies the
service-owned schema through an ephemeral migration pod, and grants a limited
runtime role SELECT/INSERT. A separate catalog role receives SELECT on Valled's
transform catalog. Migration resources carrying the admin connection are removed
with the migration pod. Runtime credentials remain in mounted/sealed resources.
The launcher preserves existing native descriptors and other services' resources
while updating the controller with the new descriptor. A private controller
snapshot is retained under `.local-k3s/facts/controller-before.json` for recovery.

The launcher registers/activates the example definition and deploys the
`document-facts` world beside the existing complaint world. Its first execution
scope is the existing trusted public worker identity, `valle:public`; the
`local/facts-lab` catalog namespace is configuration, not a claim of multi-user
or tenant authorization. Neither the service nor the launcher creates a model,
new queue owner, automatic database-change watcher or arbitrary SQL interface.

`prove` schedules a **fresh C.H. Robinson complaint execution**, verifies its
66-page text and Vroster-routed prose output, and explicitly schedules the fact
stage against that committed prose object. It verifies the resulting identifier
assertions and source-page pointers. It restarts the fact pod and replays the
admitted work envelope through JetStream, checking no duplicate assertions.
It temporarily activates revision 2, verifies old work remains pinned to revision
1 and new work uses revision 2, and restores the original active revision.
The different definition revisions retain separate assertion records.

Reports are stored under `.local-k3s/facts/proofs/<execution>/`. They contain
references, verification reports and bounded fact-query output. Keep this state
private and retain the runtime resource state for subsequent deployments.

## Commit and recovery

Input bytes are read in bounded chunks and verified against the immutable
reference. Limits are at most 16 MiB input, 10,000 source rows and 8 MiB of
assertion records. Output is content-addressed, create-only, read back and
verified before PostgreSQL commit. A failed transaction can leave an unreferenced
immutable output object; retry reconciles it instead of changing its contents.

The assertion rows and execution receipt commit in the same transaction. A
receipt fingerprint includes the binding, source references, exact definition
and execution scope. Reuse with different work fails. Concurrent replicas
serialize on the receipt key before inserting assertions. A crash after database
commit but before worker acknowledgment is recovered from that same receipt.
Vworker then publishes the normal durable result reference. Database triggers
reject updates/deletes to assertion and receipt history.

Fact IDs include the namespace, execution scope, exact definition, immutable
source, source-row pointer and assertion content. A new definition revision
produces separately attributable assertions; this first version does not
supersede or retract previous assertions automatically.

## Texas label mapping

On the prepared dev stack with the fact resources already provisioned, run
`python3 scripts/facts-dev.py images` and
`python3 scripts/facts-dev.py deploy-texas` from the Valle root. The second
command adds the `valle:vtransform@0.2.0` descriptor, activates
`tec-coh-contribution-balance` in `local/texas-facts`, and deploys the
[Texas fact binding](../crates/valled/examples/fact-blueprints/texas-filing-facts.val).
This namespace is separate from the older USDOT service's catalog.

A work request for `texas-filing-facts` and system `texas_facts` selects the
definition by ID and carries the immutable `document-text-v1` reference
followed by its `target-capture-v1` reference. Use the two objects recorded
for the same Vux acquisition execution. Valled pins the revision and the
fact service verifies both digests, checks the capture's PDF SHA-256 against
the extracted document, and retains the exact capture reference with the
page and span evidence. The read scopes for text and capture are configured
separately in the binding.

Use `valled schedule --file <work.json>` for the current dev proof. A direct
route carries one output at a time. Joining the saved text and capture in
Vux and automatically admitting that pair are follow-up work.

### Uploaded Texas filing and ClickHouse projection

The [upload world](../crates/valled/examples/fact-blueprints/texas-upload-facts.val)
accepts a public Texas C/OH PDF through Vextract. Register and activate
`tec-coh-uploaded-contribution-balance` in `local/texas-upload-facts` using
the [Sact definition](../../sact/runners/vtransform/facts/tec-coh-uploaded-contribution-balance.json),
then submit the world with Valled. Upload the PDF into `valle-evidence/sources`
and schedule Vextract with the returned `document.pdf` reference. The deployed
route submits its text output to Vtransform and Valled pins the rule revision.

The upload rule gets the filer ID and reporting dates from the form.
The evidence carries the source SHA-256 and the balance's page and span.
An upload has no authoritative Texas filing ID. The existing fetched-filing
rule gets that ID from the verified capture.

In the local proof, uploading the saved PDF for filing `101040189` produced
one unreviewed assertion for filer `00019652`, period end `2026-02-21`,
and `56,967,555` USD cents on page 2. Re-admitting the same request returned
the original job and the ledger held one assertion.

The [ClickHouse schema](../../sact/runners/vwriter/examples/tec-balances/schema.sql)
and [projection query](../../sact/runners/vwriter/examples/tec-balances/project.sql)
were run against a disposable ClickHouse database using the digest-verified
MinIO assertion objects from the upload and the prior fetched-filing proof.
The caller supplies the trusted space and verified batch digest as query
parameters. The view returns one row per assertion even after repeat inserts.
The upload row has a null filing ID and the captured row has the ID from the
URL. Both cite the same evidence, so they are two assertions about one source.

This used the local operator path. Next, wire the projection into Vwriter,
derive the space from the deployment, and expose a bounded filer/date lookup
for Vux and Wallace. A second-year Wallace fetch needs an approved target and
an automatic handoff of its verified capture and text to the fetched-filing rule.

## Query contract

`POST /v1/facts/query` uses the existing mounted-token and deployment/space header
authentication, and selects one configured binding:

```json
{"binding_id":"document_facts","subject":null,"predicate":"mentions_identifier","after":null,"limit":25}
```

The response contains `facts` and an optional `next_after` keyset cursor. Each
record includes its source ObjectRef, source-row pointer, exact definition,
evidence and review status. Filters are parameterized; callers cannot supply
SQL, a database URL or a namespace. Results are limited to 100 rows and 1 MiB.
Queries are live listings, not snapshot-isolated pagination across concurrent
writes. The proof opens a temporary loopback port-forward and checks that an
unauthenticated query is refused. There is no public service listener.

Vux blueprint authoring, VAPI fact queries and Wallace's MCP evidence tools are
not connected to this endpoint yet. Automatic Vprose-to-fact routing and
change-driven dependent blueprints remain separate integration work; the fact
stage in this proof is explicitly submitted by the operator.

## Code and checks

- [Shared blueprint contract](../crates/core/src/fact_blueprints.rs) and
  [versioned definition envelope](../crates/core/src/services.rs).
- [Valled catalog CLI](../crates/valled/src/cli/transform.rs) and
  [per-binding authority](../crates/valled/src/proto/transform.rs).
- Sact: `services/rust/vtransform/src/fact_engine.rs`, `fact_store.rs`,
  `fact_artifacts.rs`, `fact_backend.rs`, and `migrations/0001_facts.sql`.

```sh
# In Sact:
cargo test --offline --locked -p vtransform
cargo clippy --offline --locked -p vtransform --all-targets --no-deps -- -D warnings
# Disposable PostgreSQL database only; the test creates service tables:
VFACT_TEST_POSTGRES_URL=postgres://... cargo test --offline --locked -p vtransform \
  --test facts postgres_atomic -- --ignored
# In Valle:
cargo test --offline --locked -p core -p valled --lib
cargo test --offline --locked -p valled --test vtransform_plan
python3 scripts/check-code-maps.py --require-siblings
```
