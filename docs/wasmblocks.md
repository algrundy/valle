Gumpla WASM Block Architecture — Revised Direction

Status: Design
Date: July 2026

Core Model

Gumlang compiles each declarative block into an independently deployable WebAssembly component.

A component is a Gumlang block, such as:

fact
query
search
compare
view
flow
action

A component is not an individual browser step or internal operation. It is the compiled implementation of one complete Gumlang block.

A manifest composes those block components into an investigation pipeline.

.gum block
    ↓
Gumlang compiler
    ↓
WASM component
    ↓
stored in ClickHouse
    ↓
referenced by a Gumplan manifest
    ↓
executed by gumd through Wasmtime

The resulting system supports adding and updating investigation capabilities without recompiling or restarting the host.

⸻

Architectural Goals

The architecture is designed around:

* independently deployable Gumlang blocks
* no host recompilation for new pipelines
* no long-lived pipeline processes
* deterministic block versions
* capability-restricted execution
* composable investigation manifests
* event-driven orchestration
* one operational and analytical database
* human-readable auditing through Snoop

The heavy work remains in native Gumpla services. WASM components contain compiled block behavior and invoke coarse host capabilities.

⸻

Terminology

Block

A named Gumlang declaration:

fact utah.business_entity {
    ...
}

or:

query utah.related_addresses {
    ...
}

Component

The compiled WASM artifact produced from one block.

fact utah.business_entity
    ↓
utah.business_entity.wasm

Manifest node

An invocation of a block component within a composed investigation.

The same component may appear in multiple manifests or potentially more than once within one manifest using different parameters.

Internal flow step

A browser action inside a flow block:

step open_results {
    action: click
    selector: ".result"
}

These steps remain internal data inside the compiled flow component. They are not separate WASM components.

⸻

The Three Primary Layers

1. Gumlang — Language and Compilation

Gumlang remains the language frontend.

Its responsibilities are:

* Pest grammar
* parsing
* AST generation
* semantic validation
* block-reference validation
* feeding-rule validation
* manifest validation
* typed intermediate representation
* WASM component generation
* manifest generation

Gumlang does not directly execute ClickHouse queries, Tantivy searches, browser automation, or external actions.

Its output is:

validated block IR
    ↓
generated Rust guest
    ↓
WebAssembly component

Each .gum block can be compiled and deployed independently.

gum compile facts/utah_business_entities.gum

Compilation produces:

* WASM component byte location
* component metadata
* source hash
* interface version
* block version
* declared input and output capabilities

The compiled component is inserted into ClickHouse and becomes available immediately.

⸻

2. ClickHouse — Unified Store

ClickHouse remains the central store for:

* WASM component bytes
* component metadata
* Gumplan manifests
* investigation runs
* Snoop events
* completion and failure records
* operational history
* facts and analytical data

The system does not require a separate scheduler database.

This is intentional. Snoop already records what blocks did, whether they completed, what they produced, and why they failed. Gumd can consume that same durable event stream to determine what becomes runnable next.

The relationship is:

component executes
    ↓
Snoop records outcome
    ↓
gumd reads outcome
    ↓
manifest conditions are reevaluated
    ↓
newly eligible components run

Gumd is not coupled to the internals of the component. It only consumes the shared operational record already produced for auditing.

⸻

3. Gumd — Manifest Orchestrator

Gumd executes manifest nodes.

It does not understand Gumlang source syntax and does not implement block behavior itself.

Its responsibilities are:

* load a manifest version
* instantiate a pipeline run
* pin exact component versions
* evaluate dependency conditions
* identify runnable manifest nodes
* load component bytes
* execute components through Wasmtime
* observe Snoop completion and failure events
* release downstream nodes
* apply retries, timeouts, and cancellation rules
* mark the overall run complete or failed

Conceptually:

manifest
    ↓
resolve component versions
    ↓
create run
    ↓
find eligible node
    ↓
load WASM component
    ↓
execute
    ↓
Snoop event appears
    ↓
evaluate dependents

Gumd does not need an in-memory pipeline graph to remain authoritative. The manifest and persisted run events describe the actual execution state.

⸻

Component Storage

Each compiled block is stored as an immutable versioned component.

CREATE TABLE gumpla_ops.components (
    component_id       String,
    block_name         String,
    block_type         LowCardinality(String),
    version            UInt32,
    wasm_bytes         String,
    source_hash        String,
    interface_version  String,
    metadata           String,
    compiled_at        DateTime64(3)
)
ENGINE = MergeTree
ORDER BY (block_name, version);

A component should have a deterministic identity derived from information such as:

block name
block version
source hash
compiler version
WIT interface version
WASM content hash

For example:

component_id =
    sha256(
        block_name
        + source_hash
        + compiler_version
        + interface_version
    )

Component rows remain immutable.

Updating a block means inserting a new component version, not replacing the old bytes.

⸻

Version Pinning

A manifest may refer to a logical block name:

utah.business_entities

But each investigation run must resolve that name to an exact immutable component before execution begins.

logical reference:
    utah.business_entities
resolved run reference:
    component_id: sha256:abc123...
    version: 7

This prevents one investigation run from mixing versions:

node A using version 6
deployment occurs
node B unexpectedly using version 7

The rule is:

Names are mutable deployment references. Runs execute immutable component identities.

New runs may use the latest compatible version. Existing runs continue using their pinned versions.

⸻

Gumplan Manifest

The manifest describes composition between block components.

It does not contain executable implementation logic. It describes:

* which components participate
* their manifest-local node names
* dependencies
* inputs and outputs
* conditions
* parallel branches
* retries
* timeouts
* execution policies
* terminal outcomes

Example:

pub struct GumManifest {
    pub manifest_id: String,
    pub name: String,
    pub version: u32,
    pub schema_version: u32,
    pub nodes: Vec<ManifestNode>,
    pub dependencies: Vec<Dependency>,
}
pub struct ManifestNode {
    pub node_id: String,
    pub block_name: String,
    pub block_type: BlockType,
    pub parameters: Vec<Parameter>,
    pub retry_policy: RetryPolicy,
    pub timeout_ms: Option<u64>,
}
pub struct Dependency {
    pub upstream_node: String,
    pub downstream_node: String,
    pub condition: ActivationCondition,
}

A node references a component. It is not itself the component.

For example:

component:
    query utah.related_addresses
manifest node:
    analyze_officer_addresses
references:
    query utah.related_addresses
parameters:
    jurisdiction = "Utah"

That leaves room for reusing a compiled block in several investigations.

⸻

Manifest Conditions

Manifest conditions should remain declarative.

Examples:

all upstream nodes completed
all upstream nodes succeeded
any upstream node produced results
a required artifact exists
a result count is greater than zero
a flow capture completed
an action failed

Conditions should compile into a structured predicate representation rather than arbitrary scripts.

pub enum ActivationCondition {
    AllSucceeded,
    AllCompleted,
    AnySucceeded,
    OutputExists {
        output: String,
    },
    MetricComparison {
        metric: String,
        operator: ComparisonOperator,
        value: ScalarValue,
    },
}

Gumd evaluates these conditions against Snoop events and output records.

⸻

Snoop as the Operational Event Stream

Snoop is both:

* the human-readable audit history
* the durable event source Gumd observes

A Snoop event may describe:

component started
component completed
component failed
flow submitted
capture completed
facts emitted
query produced results
search returned documents
action exited
retry scheduled

Example schema:

CREATE TABLE gumpla_ops.snoop_log (
    event_id          String,
    run_id            String,
    manifest_id       String,
    node_id           String,
    component_id      String,
    block_name        String,
    event_type        LowCardinality(String),
    status            LowCardinality(String),
    attempt           UInt32,
    duration_ms       Nullable(UInt64),
    rows_processed    Nullable(UInt64),
    facts_emitted     Nullable(UInt64),
    output_refs       Array(String),
    error_message     Nullable(String),
    detail_json       String,
    observed_at       DateTime64(3)
)
ENGINE = MergeTree
ORDER BY (run_id, node_id, observed_at);

Gumd determines the latest known node state from this stream.

Conceptually:

SELECT
    node_id,
    argMax(status, observed_at) AS current_status
FROM gumpla_ops.snoop_log
WHERE run_id = ?
GROUP BY node_id;

This keeps the operational model append-oriented.

Rather than repeatedly mutating one row:

pending → running → complete

the system records:

node_created
node_started
node_completed

The latest event describes current state, while the complete history remains available.

⸻

Execution Claims and Idempotency

Because Gumd reacts to persisted events, execution must tolerate duplicate observation and restart.

Every manifest-node invocation receives a deterministic execution identity:

execution_id =
    hash(run_id + node_id + pinned_component_id)

Before running a node, Gumd records an execution claim event.

The component and host capabilities receive the execution ID as an idempotency key.

RunContext {
    run_id,
    manifest_id,
    node_id,
    component_id,
    execution_id,
    attempt,
}

If Gumd restarts or sees the same readiness condition twice, the host can recognize that the operation has already completed or is currently running.

For the initial single-Gumd deployment, coordination remains straightforward. The deterministic claim and receipt model also leaves room for multiple workers later without redesigning block semantics.

⸻

WebAssembly Component Contract

Each Gumlang block compiles to one WebAssembly component.

Every component exports a small common interface:

package gumpla:block;
world gumpla-block {
    import host;
    export describe: func() -> block-description;
    export run: func(context: run-context)
        -> result<run-receipt, block-error>;
}

The component does not export every internal browser step.

For a flow block, the compiled step instructions are embedded inside the component.

For a query block, the compiled query plan is embedded inside the component.

For a fact block, the source bindings, joins, templates, and output declarations are embedded inside the component.

⸻

Host Capabilities

Components do not receive ambient access to the host machine.

They invoke explicit capabilities exposed through WIT.

Examples:

interface host {
    ingest-facts: func(
        context: operation-context,
        job: fact-job
    ) -> result<operation-receipt, host-error>;
    run-query: func(
        context: operation-context,
        plan: query-plan
    ) -> result<operation-receipt, host-error>;
    run-search: func(
        context: operation-context,
        plan: search-plan
    ) -> result<operation-receipt, host-error>;
    submit-flow: func(
        context: operation-context,
        plan: flow-plan
    ) -> result<submission-receipt, host-error>;
    run-action: func(
        context: operation-context,
        action: action-plan
    ) -> result<operation-receipt, host-error>;
    emit-snoop: func(event: snoop-event);
}

These should be coarse operations.

WASM components should not process millions of rows through the WIT boundary. Native services perform bulk work and return receipts.

⸻

Receipts and Outputs

Large datasets remain in Gumpla’s native stores.

The component receives output references and metrics:

record operation-receipt {
    operation-id: string,
    outputs: list<output-ref>,
    metrics: list<metric>,
}
record output-ref {
    output-id: string,
    output-kind: output-kind,
    reference: string,
    content-hash: option<string>,
}

Examples of outputs:

ClickHouse fact batch
query result reference
Tantivy document set
WARC artifact
capture report
renderable Gumware result
action report

The manifest can require these output types before downstream nodes become eligible.

⸻

Block-Specific Behavior

Fact component

A fact component contains:

* source declarations
* field bindings
* joins
* identity templates
* value mappings
* flags
* provenance declarations
* output target

It calls the native fact-ingestion host capability.

The native host performs:

* file retrieval
* streaming row processing
* hash joins
* CSV generation
* ClickHouse loading

The WASM component does not ingest millions of rows itself.

⸻

Query component

A query component contains a validated query plan.

It calls the native ClickHouse query capability.

Prefer a typed query plan or validated compiler IR over unrestricted raw SQL for third-party components.

The result is persisted or referenced through an operation receipt.

⸻

Search component

A search component contains:

* index selection
* literal search terms
* dynamic field bindings
* filters
* limits
* result-routing declarations

It calls the native Tantivy search capability.

⸻

Compare component

A compare component receives references to two upstream result populations and invokes the native comparison capability.

Its manifest node should not become eligible until both required inputs exist.

⸻

View component

A view component creates or refreshes a reusable analytical definition.

It does not create arbitrary hidden stores. It produces a saved Gumpla/ClickHouse analytical artifact according to the view rules.

⸻

Action component

An action component delegates imperative work to an approved external program.

It does not turn Gumlang into a scripting language.

The host controls:

* executable allowlists
* arguments
* environment variables
* timeout
* output capture
* exit status

⸻

Flow component

A flow component contains the browser automation plan, including its internal steps.

When run, it calls:

submit-flow

The component receives a durable submission receipt and exits.

It does not remain alive while Deno and the browser operate.

Execution continues asynchronously:

flow component
    ↓
submit plan
    ↓
Gumitm
    ↓
Deno worker
    ↓
Pingora proxy
    ↓
Capture Core
    ↓
WARC and artifacts
    ↓
Snoop completion event
    ↓
Gumd releases downstream nodes

The manifest node is only considered complete when the corresponding capture-completion event exists—not merely when submission succeeds.

⸻

Gumitm

Gumitm is the browser and web-capture execution service.

It owns:

* Deno worker communication
* browser session lifecycle
* flow-step sequencing
* retries
* timeout handling
* browser/proxy correlation
* completion reporting

Its control plane accepts compiled flow plans from the host capability.

Its proxy plane uses Pingora.

⸻

Pingora

Pingora provides the programmable proxy layer for browser capture.

Its responsibilities are:

* proxying browser traffic
* associating traffic with run and flow identities
* forwarding captured responses to Capture Core
* enforcing capture policy
* exposing request and response metadata

Pingora does not orchestrate manifests or determine pipeline readiness.

⸻

Wasmtime Runtime

The Gumpla host maintains a reusable Wasmtime engine and component cache.

Each invocation receives a fresh bounded store.

shared Engine
shared compiled-component cache
per invocation:
    new Store
    memory limit
    execution timeout
    fuel or epoch deadline
    capability allowlist
    host-call limits

WASM provides isolation, but the host must enforce resource limits explicitly.

Components should receive no ambient filesystem, network, process, or environment access unless that capability is intentionally provided.

⸻

Deployment

Add a block

gum compile facts/utah_training_vendors.gum

This:

1. parses and validates the Gumlang block
2. generates a Rust guest
3. compiles it to a WebAssembly component
4. hashes the component
5. inserts the bytes and metadata into ClickHouse

It becomes available without restarting Gumd.

Add a manifest

gum manifest investigations/utah_appropriations.gum

This:

1. validates block references
2. validates dependencies
3. validates input/output compatibility
4. rejects cycles or impossible conditions
5. serializes the manifest
6. inserts the immutable version into ClickHouse

Update a block

gum compile facts/utah_training_vendors.gum

A new immutable component version is inserted.

* existing runs retain pinned versions
* new runs resolve the latest compatible version
* no host restart is required

⸻

Manifest Serialization

MessagePack remains a reasonable canonical format because manifests are generated rather than manually authored.

The important properties are:

* deterministic serialization
* schema versioning
* content hashing
* immutable manifest versions
* exact component pinning
* an inspection command

For debugging:

gum inspect-manifest utah.appropriations --json

Gumplan schema versions should remain independent from Gumlang language versions.

Gumlang version:
    source language semantics
Gumplan schema version:
    compiled orchestration contract
WIT version:
    host/component capability interface

⸻

Revised System Diagram

                  Gumlang source
                         ↓
              parse + validate + compile
                         ↓
        ┌────────────────┴────────────────┐
        ↓                                 ↓
WASM block components             Gumplan manifest
        ↓                                 ↓
        └──────────── ClickHouse ─────────┘
                         ↓
                       Gumd
              evaluate ready manifest node
                         ↓
                 load pinned component
                         ↓
                      Wasmtime
                         ↓
              native host capability
        ┌────────┬────────┬────────┬────────┐
        ↓        ↓        ↓        ↓        ↓
      Facts    Query    Search   Action   Gumitm
                                             ↓
                                            Deno
                                             ↓
                                           Pingora
                                             ↓
                                        Capture Core
                                             ↓
                                           Artifacts
                         ↓
                      Snoop event
                         ↓
               ClickHouse operational log
                         ↓
             Gumd evaluates dependents

⸻

Core Principles

1. A WASM component corresponds to one Gumlang block.
2. Manifest nodes invoke block components.
3. Internal flow steps remain inside a flow component.
4. ClickHouse remains the unified component, manifest, data, and operational-event store.
5. Snoop provides the durable completion and failure stream Gumd consumes.
6. Gumd reacts to manifest conditions and persisted events rather than block internals.
7. Every run pins exact component versions.
8. Components are short-lived and capability-restricted.
9. Bulk data stays native; WASM receives plans and receipts.
10. Flows submit asynchronous work to Gumitm and then exit.
11. Execution must be idempotent and restartable.
12. The manifest describes composition; it does not become a second scripting language.
13. No host recompilation or restart is required to add blocks or investigations.

The clean mental model is:

Gumlang defines blocks.
Blocks compile into WASM components.
Gumplan composes component invocations.
Gumd reacts to Snoop events and runs what is eligible.
ClickHouse holds the shared operational and investigative record.