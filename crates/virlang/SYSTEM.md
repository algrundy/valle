# Virlang system contract v1

Virlang declares durable evidence-processing systems. It does not contain user
queries, searches, comparisons, dashboards, shell commands, secrets, container
images, hostnames, credentials, or tenant-specific target identifiers.

## Compilation chain

```text
immutable Virlang source
  -> validated SubsystemSource
  -> immutable SubsystemBundle
  -> tenant/target Activation
  -> least-privilege WorkerPlan slices
  -> virgild deployment reconciliation
```

`virgild` records the source, manifest, declared topology, activation, replica
intent, and observed worker containers. The Virlang compiler and deployment
planner are libraries inside that control-plane process.

## Planes

Target lanes perform finite work on documents: acquisition, normalization,
classification, extraction, candidate production, and fact proposal. Enrichment
lanes consume committed events and maintain derived knowledge. Authorities own
canonical acceptance. Projections are disposable read models.

## Message semantics

- `work` means exactly one pool is responsible for attempting an operation.
- `event` means a durable state transition occurred and may be consumed by many.
- `audit` is a separate security record and is not a business-data rail.

Delivery is at least once. Every work envelope therefore needs an idempotency
key, execution ID, target ID, input digests, attempt, and causation event ID.
Partitioned ordering preserves order only for the declared key; global FIFO is
not promised.

## Ownership

Each canonical invariant and projection resource has one logical owner. A
logical owner may have partitions, with one active writer per partition.
Content-addressed MinIO namespaces may have multiple appenders because keys are
derived from verified content. Ordinary workers may only request read or
content-addressed append grants.

Authorities emit canonical events. Enrichment may write its owned projection or
send a proposal back through an authority; it never silently promotes an
analytical inference into a canonical fact.

## Tenancy and targets

A subsystem is reusable. An activation binds it to one tenant and either an
explicit target set or a cohort. A target is carried in work envelopes and may
be a partition key; it does not require a unique subsystem or container.

## Worker isolation

Each compiled worker plan contains only its subscriptions, publications,
components, resources, scaling, ordering, tenant binding, and audit identity.
Extraction workers never receive fact-authority, ClickHouse, or Tantivy write
credentials merely because those resources appear elsewhere in the subsystem.

## Static rejection rules

The compiler rejects duplicate node IDs, empty contract boundaries, invalid
scaling, zero partitions, unknown document routes, missing contract producers,
unconsumed internal outputs, duplicate resource writers, empty Vact component
sets, and fact requirements that refer to undeclared document types.

Future rules should add explicit cycle checking, capability-policy evaluation,
schema-registry resolution, component contract compatibility, and activation
resource-binding completeness. These belong in compilation, not worker startup.

## Parser

The implementation uses a bounded hand-written parser for top-level
`kind name { field: value }` declarations. `grammar.ebnf` documents the surface
grammar but is not an implementation dependency. Semantic structure and all
cross-declaration rules live in typed lowering and validation, not parser tricks.
