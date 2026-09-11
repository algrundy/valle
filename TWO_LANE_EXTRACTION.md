# Two-Lane Extraction and Large-Data Runtime Plan

## Status

Design direction and implementation backlog. This document describes how Valle
can process very large objects without routing all data through Vworker memory,
while preserving the existing user-facing concepts of systems, extractors,
contracts, and facts.

## Outcome

Valle should support two interchangeable execution lanes behind one extraction
contract:

1. **ClickHouse-direct extraction** for structured objects that ClickHouse can
   safely read from MinIO and transform using an approved, versioned transform.
2. **Streaming extraction** for documents and formats that require component or
   service code.

Users compose an extractor. They do not wire storage engines or choose a data
movement strategy. Valle detects the physical format, checks the extractor's
registered implementations, and selects the safe lane for each unit of work.

The governing distinction is:

> Valle may infer the file's mechanics, but it must not infer the file's
> meaning.

Detecting CSV, TSV, Parquet, compression, encoding, or a ZIP container is a
mechanical observation. Deciding that column three means annual revenue is a
semantic interpretation and must come from an approved extractor release,
contract, configuration, and versioned transform.

## Storage model

Original evidence remains in its original format. Parquet is the structured
interchange layer, not the universal document format.

| Material | Canonical location |
| --- | --- |
| Uploaded PDF, ZIP, CSV, JSON, HTML, DOCX | Immutable original object in MinIO |
| Upload state, ownership, and provenance | Authoritative metadata store |
| Extracted tables and fact candidates | Bounded Parquet shards in MinIO |
| Actively queryable candidates | ClickHouse `fact_candidate` tables |
| Derived facts | ClickHouse `fact` tables |
| Evidence for a candidate or fact | References to immutable source objects |
| Batched Vnet captures | Parquet in MinIO, subject to deletion policy |

Keeping uploaded originals as independent objects preserves exact evidence,
allows deterministic reprocessing, and gives deletion a precise target. Putting
many independent documents into a shared Parquet payload makes deletion require
rewriting and purging the entire containing object.

## Logical execution contract

Both lanes must implement the same logical operation:

```text
ObjectRef + extractor release + configuration
    -> candidate output + extraction receipt
```

Both must have the same observable behavior:

- the same input and output contracts;
- the same candidate schema and validation rules;
- the same source and evidence lineage;
- the same success, rejection, and failure model;
- the same idempotency and retry behavior;
- the same completion envelope shape; and
- the same authorization boundary.

The selected lane is audit metadata. Downstream systems must not need different
topology for direct and streaming executions.

## Data paths

### ClickHouse-direct lane

```text
Vworker
  -> validates the job and requests an approved transform
  -> ingestion service authorizes and resolves the transform
  -> ClickHouse reads the source object directly from MinIO
  -> ClickHouse transforms and inserts fact candidates
  -> ingestion service records a receipt
  -> Vworker publishes the ordinary extractor-completed envelope
```

The large bytes travel from MinIO to ClickHouse. Vworker and the ingestion
service exchange references, identities, counts, and status only.

This lane is appropriate only when:

- the detected physical format is supported by ClickHouse;
- a signed, enabled transform is registered for the selected extractor release;
- the transform accepts the exact input contract and produces the exact output
  contract;
- the source is an immutable object in an approved tenant location;
- the principal and deployment are authorized to use the release and transform;
  and
- ClickHouse can reach the configured MinIO route.

An object being CSV is not sufficient. A registered transform must understand
the semantic schema of that CSV.

### Streaming lane

```text
MinIO original
  -> verified disk-backed artifact
  -> component or service reads bounded chunks
  -> bounded Parquet candidate shards in MinIO
  -> ingestion service asks ClickHouse to read the shards
  -> ClickHouse inserts fact candidates
  -> Vworker publishes the ordinary extractor-completed envelope
```

This lane handles PDFs, filing HTML, office documents, complicated XML, WARC,
archives, specialized parsers, and any input for which direct execution is not
confidently available.

The streaming extractor holds parser state, bounded input buffers, and one
bounded output batch. It never needs the complete input or complete output in
memory.

## Exposing the transform concept

The backend needs a real transform concept even if the user never sees a node
named `transform`. A transform is not quite a WASM component and is not a
general-purpose service: it is a versioned, authorized implementation that lets
an extractor's semantic contract execute inside ClickHouse.

### Option 1: Keep the user-facing concept as `extractor` (recommended)

The Vux catalog contains extractor cards. Valang continues to say:

```valang
system extract-company-records {
    version: 1.0.0
    uses: virgil:company-record-extractor@1.0.0
    role: extractor

    on: [company-records.changed]
    reads: [company-records]
    writes: [company-candidate]
    run-on: documents
}
```

The selected extractor release declares one or more internal implementations.
Valle chooses between them using the observed input format and policy.

In Vux, execution details may show:

```text
Extractor: Company record extractor 1.0.0
Detected input: gzip-compressed CSV
Execution: optimized structured ingestion
```

`Execution` is status, not an editable topology choice.

Advantages:

- preserves the mental model already used by Valang and the builder;
- keeps equivalent work represented by one node;
- prevents users from accidentally choosing the slow or incompatible lane;
- permits runtime selection because different jobs may contain different
  physical formats; and
- leaves pipelines stable when a better implementation is introduced.

Risk:

- the UI must make execution details inspectable enough that automatic behavior
  does not feel mysterious.

### Option 2: Keep `extractor`, expose an advanced execution policy

The extractor remains the node, but an advanced deployment setting permits:

```text
Execution policy: automatic | streaming-only
```

`automatic` is the default. `streaming-only` is useful for diagnosis, output
equivalence tests, and temporarily disabling a suspect direct transform.

A user should not normally receive a `direct-only` option. Direct execution may
be impossible for a particular object, and forcing it would turn a safe fallback
into an operational failure. A direct-only setting, if ever needed, should be an
operator or test control rather than normal userspace.

Advantages:

- provides a safe escape hatch;
- supports comparison and incident response; and
- does not change the world graph.

Risk:

- exposing it too prominently invites cargo-cult configuration.

### Option 3: Model the transform as an implementation of an extractor release

This is the recommended backend representation and can be combined with Option
1 in the user interface.

Conceptually:

```rust
pub struct ExtractorRelease {
    pub identity: ReleaseIdentity,
    pub reads: BTreeSet<ContractId>,
    pub writes: BTreeSet<ContractId>,
    pub configuration_schema: Option<ObjectRef>,
    pub implementations: Vec<ExtractionImplementation>,
}

pub enum ExtractionImplementation {
    ClickHouseTransform(ClickHouseTransformRef),
    Component(ComponentReleaseRef),
    Service(ServiceReleaseRef),
}
```

An implementation selector additionally records supported physical formats,
required capabilities, configuration restrictions, and priority. Valled pins
the authorized implementation set and its digests during deployment. Vworker
selects one implementation per input object.

Advantages:

- gives the backend an honest model;
- lets one semantic extractor have optimized and general implementations;
- keeps every implementation independently versioned and revocable; and
- permits future implementations without changing Valang.

Risk:

- extending `ComponentRelease` indiscriminately could make the existing release
  type incoherent. A focused extractor-release or execution-implementation type
  may be cleaner than pretending SQL is a WASM artifact.

### Option 4: Expose `transform` as a first-class Vux/Valang node

An explicit model could look like:

```valang
system normalize-company-records {
    uses: virgil:company-record-transform@1.0.0
    role: transform
    reads: [company-records]
    writes: [company-candidate]
}
```

Advantages:

- makes the physical implementation explicit;
- is useful to technical operators authoring data-engineering pipelines; and
- allows transforms that are meaningful independent of extraction.

Disadvantages:

- exposes a storage-engine optimization in the semantic world graph;
- makes users choose between concepts with equivalent results;
- makes a CSV-to-candidate path visually different from a PDF-to-candidate path;
- increases the chance of crossed contracts and incorrect lane selection; and
- makes changing implementation require editing and redeploying the world.

This should not be the default Valle experience. It may later be useful in an
operator-oriented or low-level data-engineering surface.

### Option 5: Present it as an ingestion service

The ClickHouse operation could be cataloged as a service such as
`candidate-ingestor`.

Advantages:

- accurately communicates that a privileged service owns ClickHouse writes;
- fits the runtime's component/service distinction; and
- makes the security boundary visible to operators.

Disadvantages:

- asks ordinary users to place infrastructure plumbing in their world;
- leaks ClickHouse and MinIO into the composition model; and
- creates different graphs for outputs that should be semantically identical.

The ingestion service should exist operationally, but should normally remain a
runtime dependency of the extractor rather than a user-authored system.

### Recommended layering

Use different levels of visibility for different audiences:

| Layer | Representation |
| --- | --- |
| Vux world builder | One extractor node |
| Valang | `role: extractor`, semantic reads/writes, extractor release reference |
| VGate | Extractor release plus signed, versioned implementation metadata |
| Valled plan | Pinned allowed implementations, transform digests, and capabilities |
| Vworker | Per-object automatic lane selection and safe fallback |
| Operator/audit view | Exact selected lane, implementation digest, and reason |

This keeps the user model small without hiding behavior from debugging,
security, or reproducibility tooling.

## Transform lifecycle and security

A ClickHouse transform is executable code for security and lifecycle purposes,
even when represented as SQL. It must not be an unversioned string stored in an
ordinary configuration field.

Each transform needs:

- stable ID and semantic version;
- content digest;
- publisher identity and signature;
- extractor release association;
- accepted input contracts;
- accepted physical formats;
- produced candidate contracts and schema versions;
- configuration schema and limits;
- required capabilities;
- enabled, deprecated, and revoked state;
- creation and modification timestamps; and
- an immutable SQL/template artifact or equivalent compiled representation.

VGate should gate and catalog transforms. Valled should reauthorize and pin the
exact transform digest during authoritative deployment. Runtime selection may
choose among the pinned implementations; it must not discover and execute an
unreviewed newer transform after deployment.

The privileged ingestion service must accept a transform ID/digest, not arbitrary
SQL. It resolves the approved template and constructs the query itself. It must
also reject arbitrary object URLs, cross-tenant references, unknown schemas, and
mutable source locations.

## Format inspection

Inspect objects when uploads are finalized. Do not trust only the extension,
browser `Content-Type`, or user selection.

Record a versioned observation similar to:

```rust
pub struct FormatObservation {
    pub media_type: String,
    pub format: DataFormat,
    pub compression: Option<Compression>,
    pub encoding: Option<TextEncoding>,
    pub container: Option<ContainerFormat>,
    pub confidence: DetectionConfidence,
    pub detector_version: String,
}
```

Inspection should consider:

- magic bytes;
- compression and container type;
- character encoding;
- delimiter and quoting characteristics;
- header presence;
- approximate record shape;
- whether seek access is required; and
- whether nested objects are present.

The observation describes physical representation. The input contract still
describes meaning. Low-confidence observations use the streaming lane.

## Common request and receipt

The two lanes should accept one request shape:

```rust
pub struct ExtractionRequest {
    pub tenant_id: String,
    pub execution_id: Uuid,
    pub source: TypedObjectRef,
    pub extractor_release: ReleaseRef,
    pub input_contract: ContractId,
    pub output_contract: ContractId,
    pub configuration: serde_json::Value,
}
```

They should produce one receipt shape:

```rust
pub struct ExtractionReceipt {
    pub execution_id: Uuid,
    pub lane: ExtractionLane,
    pub implementation_digest: ContentDigest,
    pub source_digest: ContentDigest,
    pub output_contract: ContractId,
    pub candidate_count: u64,
    pub rejected_count: u64,
    pub output_objects: Vec<TypedObjectRef>,
    pub ingestion_id: Option<String>,
}
```

For direct execution, `output_objects` may contain a rejection report or other
evidence artifacts rather than candidate Parquet. For streaming execution, it
contains the candidate shards ClickHouse ingested. The ordinary downstream
completion event should identify the logical candidate production, not require
consumers to understand that distinction.

## ClickHouse ingestion service

Create a narrowly privileged service with an operation resembling:

```text
ingest_fact_candidates(
    object_ref,
    transform_id,
    extractor_release,
    input_contract,
    output_contract,
    configuration_digest,
    ingestion_id
)
```

The service must:

1. authenticate the caller;
2. reauthorize the extractor and transform;
3. verify tenant ownership and the approved MinIO route;
4. validate the immutable object reference and expected digest;
5. resolve a fixed, registered transformation;
6. execute the server-owned ClickHouse query;
7. record the durable ingestion result;
8. return inserted and rejected row counts; and
9. report success only after ClickHouse has committed the insert.

MinIO and ClickHouse credentials stay in the service/runtime configuration, not
in envelopes, Valang, or component configuration.

Derive an idempotency identity from at least:

```text
tenant
+ source digest
+ extractor release digest
+ transform/implementation digest
+ output schema version
+ normalized configuration digest
```

Repeated delivery of an identical request must not duplicate candidates. Reuse
of an ingestion ID with different inputs must fail closed.

## Vworker large-object hardening

The present WIT read API has an offset-and-length shape suitable for bounded
reads, but the host currently materializes complete input and output byte arrays.
The backing implementation must change before running large archives.

### Input path

- Stream MinIO downloads into a disk-backed cache.
- Enforce maximum size while downloading.
- Compute and verify BLAKE3 incrementally.
- Expose verified files through positional reads rather than `Vec<u8>`.
- Reuse content-addressed verified cache entries within explicit size limits.
- Support cancellation and guaranteed cleanup.

### Output path

- Replace memory-backed pending output with a temporary file or multipart MinIO
  writer.
- Compute output digests incrementally.
- Finalize an object only after the component closes the output successfully.
- Remove incomplete temporary objects after failure or cancellation.

### Resource controls

- per-job memory limit;
- per-job temporary-storage limit;
- input and output size limits;
- maximum individual record size;
- maximum archive entry count;
- maximum decompression ratio;
- maximum nested-container depth;
- bounded execution concurrency;
- maximum in-flight bytes, not only maximum job count; and
- backpressure when disk, MinIO, or ClickHouse is slow.

Archives require special handling for path traversal, decompression bombs,
deep nesting, huge individual members, and random access to the central
directory.

## Bounded candidate output

Streaming extractors should flush candidate Parquet shards when any configured
threshold is reached:

- row count;
- uncompressed byte count; or
- elapsed time.

One oversized record needs an explicit reject, spill, or hard-failure policy. It
must not bypass memory limits merely because batch size is evaluated after the
record is added.

Every candidate should retain:

- tenant ID;
- candidate ID and contract;
- source document ID;
- source object digest;
- extractor release digest;
- implementation and configuration digests;
- evidence location;
- batch ID and row ordinal; and
- candidate schema version.

## Replication and backpressure

Large replication creates independent failure modes from large files.

Implement:

- pull-based JetStream consumption;
- explicit CPU-, memory-, and I/O-aware concurrency limits;
- per-deployment-revision durable consumers;
- acknowledgement only after durable output or ingestion commit;
- idempotent redelivery;
- graceful consumer draining;
- leases or heartbeats for long executions;
- queue-lag and resource-pressure scaling signals;
- tenant fairness; and
- separate admission limits for job count and estimated bytes.

A worker permitting ten concurrent jobs must not automatically start ten 10-GB
jobs.

## Vworker image requirements

- run as a non-root user;
- use a read-only root filesystem;
- mount an explicit writable cache/temp volume;
- declare memory and ephemeral-storage expectations;
- expose health, readiness, and drain behavior;
- shut down gracefully;
- keep storage and database credentials outside the image;
- support private certificate authorities;
- clean abandoned cache entries predictably; and
- report memory, disk, queue, and cache pressure without logging user payloads.

These properties are valuable in Docker and are prerequisites for reliable
Kubernetes scheduling later.

## Vux upload and execution experience

Vux initiates uploads, but large bytes should not pass through VAPI memory:

1. Vux requests an authorized upload session.
2. VAPI returns scoped multipart upload information.
3. The browser uploads directly to a quarantine prefix in MinIO.
4. Vux finalizes the upload.
5. A trusted process verifies the digest, size, media type, and ownership.
6. The object becomes an immutable/content-addressed source.
7. VAPI submits a unit of work containing its `ObjectRef`.

The UI should show upload progress, resume/cancel controls, inspection status,
detected format, quarantine or accepted state, extraction progress, rejection
counts, and fact compilation status.

The UI may explain which execution implementation ran, but the builder should
continue to expose the semantic extractor node.

## Deletion and lineage

Design deletion before retaining sensitive production data:

- keep independently deletable originals as independent objects;
- attach `source_document_id` to candidates and facts;
- maintain source-to-derived-object and source-to-row lineage;
- prevent a queued or retried job from resurrecting a deleted source;
- tombstone queryable rows promptly;
- compact or rewrite shared Parquet shards asynchronously;
- purge superseded immutable objects according to retention policy; and
- require stronger authorization for deletion than ordinary execution.

Vnet Parquet batches need the same consideration if individual captures can
become subject to deletion.

## Implementation backlog

### Phase 1: Freeze the contract

- [ ] Define `ExtractionRequest`, `ExtractionReceipt`, and `ExtractionLane` in a
  shared crate.
- [ ] Define the backend `ExtractionImplementation` model.
- [ ] Decide whether an extractor release wraps component/service releases or
  whether `ComponentRelease` gains a focused implementation extension.
- [ ] Define one completion envelope independent of execution lane.
- [ ] Define candidate lineage and rejection-report contracts.
- [ ] Specify normalized configuration hashing.

### Phase 2: Inspect and classify objects

- [ ] Add upload-finalization format inspection.
- [ ] Store versioned `FormatObservation` metadata.
- [ ] Separate compression/container detection from contained data format.
- [ ] Add confidence and safe streaming fallback.
- [ ] Add mislabeled, compressed, malformed, and ambiguous fixtures.

### Phase 3: Gate transforms

- [ ] Define a signed, digest-addressed transform descriptor.
- [ ] Add transform metadata and status to VGate.
- [ ] Add principal-filtered transform resolution.
- [ ] Pin transform/implementation digests during Valled deployment.
- [ ] Reauthorize pinned transforms at authoritative deployment and execution.
- [ ] Add enable, deprecate, and revoke behavior.
- [ ] Ensure SQL/templates cannot be mutated beneath an existing digest.

### Phase 4: Implement direct ingestion

- [ ] Build the constrained candidate-ingestion service.
- [ ] Configure server-side MinIO/ClickHouse routes and credentials.
- [ ] Reject arbitrary URLs and SQL.
- [ ] Add an idempotent ingestion ledger.
- [ ] Implement durable row/rejection counts and receipts.
- [ ] Register one SEC structured-data transform.
- [ ] Publish the normal extractor completion envelope after commit.

### Phase 5: Harden streaming execution

- [ ] Replace whole-object MinIO reads with streaming download and incremental
  verification.
- [ ] Replace in-memory host inputs with file-backed handles.
- [ ] Replace in-memory host outputs with file or multipart-backed handles.
- [ ] Add bounded Parquet shard generation.
- [ ] Add archive and decompression defenses.
- [ ] Add cancellation, quotas, cleanup, and backpressure.

### Phase 6: Unify lane selection

- [ ] Implement per-object automatic lane selection.
- [ ] Permit only implementations pinned by the active deployment revision.
- [ ] Fall back to streaming on unsupported or low-confidence physical formats.
- [ ] Do not fall back after a direct write may have committed; reconcile through
  the ingestion ledger instead.
- [ ] Add direct-versus-streaming output equivalence tests.
- [ ] Expose lane and selection reason in operator/audit status.

### Phase 7: Scale workers

- [ ] Bound in-flight bytes as well as concurrent jobs.
- [ ] Make acknowledgement follow durable commit.
- [ ] Verify idempotent redelivery with multiple replicas.
- [ ] Add long-job heartbeat or lease visibility.
- [ ] Add graceful draining and cancellation.
- [ ] Add cache, disk, memory, and queue-lag metrics.
- [ ] Harden the non-root Vworker image and temp-volume behavior.

### Phase 8: Complete the Vux slice

- [ ] Add direct multipart MinIO upload through an authorized VAPI session.
- [ ] Add resume, cancel, progress, and finalization states.
- [ ] Display detected format without asking the user to select a lane.
- [ ] Display the semantic extractor and configuration.
- [ ] Display execution implementation as inspectable status.
- [ ] Show candidate, rejection, and fact compilation results.

### Phase 9: Deletion and stress tests

- [ ] Propagate source deletion to candidate and fact lineage.
- [ ] Block resurrection by stale/retried work.
- [ ] Define shared-Parquet compaction and purge behavior.
- [ ] Test 100-MB, 1-GB, 10-GB, and SEC-scale inputs.
- [ ] Test mislabeled files, encoding problems, quoted newlines, malformed rows,
  truncated Parquet, ZIP bombs, and giant records.
- [ ] Test worker death during download, extraction, upload, and ClickHouse
  commit.
- [ ] Test ambiguous post-commit timeouts without duplicate insertion.
- [ ] Test multiple replicas receiving duplicate deliveries.
- [ ] Test release and transform revocation during queued and active work.

## First proof slice

The first end-to-end proof should be intentionally narrow:

1. Upload a large SEC CSV or Parquet object through Vux.
2. Finalize it as an immutable MinIO object.
3. Detect its physical format automatically.
4. Resolve an approved transform through its extractor release.
5. Have ClickHouse read the object directly from MinIO.
6. Populate `fact_candidate` idempotently.
7. Publish the ordinary extractor completion envelope.
8. Trigger the same fact worker used by streaming extraction.
9. Display the run, counts, lineage, and selected implementation in Vux.

Then force the same logical extractor through the streaming implementation and
compare normalized candidate output. That equivalence test proves Valle has one
extraction abstraction with two implementations rather than two unrelated
pipelines.

## Recommended decision

Keep **extractor** as the user-facing concept. Introduce **transform** as a real,
signed, versioned backend implementation of an extractor release. Let Valle
select the implementation per object from the set pinned by Valled, and expose
the selected implementation in execution details for transparency.

This gives users the stable Lego piece they need while giving the runtime an
honest and enforceable model for work that does not belong inside a WASM
component.
