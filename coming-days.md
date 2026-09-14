Yes—that’s a better week. It’s ambitious, but each day produces something directly consumed by the next.

The demo’s north star is:

```text
SEC bulk dataset
    ↓
extract and deduplicate CIKs
    ↓
create filing-target work
    ↓
queue targets
    ↓
vproxy/vnet fetch SEC forms
    ↓
store raw filings in MinIO
```

Later, that continues into extraction, fact candidates, facts, and search.

## Day 1 — Configurable Vwriter and Vreader

Make each a generic service that can be instantiated multiple times through configuration.

The configuration path should be:

```text
VGate catalog schema
    ↓
Vux configuration
    ↓
Valang `with`
    ↓
Valled validates and pins it
    ↓
Vworker supplies it
    ↓
Vwriter/Vreader parse typed configuration
```

The separate JSON plans in Sact should remain development fixtures—not become a second source of deployment authority.

For the demo, implement these routes:

- Vreader reads immutable MinIO objects incrementally.
- Vwriter publishes immutable MinIO objects.
- Vwriter can eventually select ClickHouse, but it does not need to be complete tomorrow.
- Both select an approved route/profile ID, never arbitrary endpoints or credentials.
- Valled resolves the route to sealed resources.
- Requests select a binding and contract, not buckets or tables.
- Large data remains streamed or reference-based.
- Progress remains optional.
- Audit, idempotency, bounds, retry classification, and digest validation remain mandatory.

End-of-day proof:

- Deploy two differently configured instances of the same reader or writer service.
- Read one MinIO object without loading it entirely into memory.
- Write an immutable output and receive its verified `ObjectRef`.
- Restart a service and repeat the same operation without duplication.

## Day 2 — Vux fact and program authoring

Finish the fact-writing interface and world/program editor.

The fact surface needs:

- Fact type selection tied to its specific fact component.
- Identity fields.
- Value fields.
- Evidence requirements.
- Confidence and provenance configuration.
- Supersession/retraction behavior.
- Preview of the generated Valang.
- Immediate validation errors.
- No backend database concepts exposed to the user.

The world/program surface needs:

- Place catalog nodes freely.
- Drag connections between compatible ports.
- Represent parallel branches visually.
- Configure Vreader and Vwriter nodes through catalog-provided forms.
- Compile the graph into Valang.
- Show exactly which contracts flow across each edge.
- Save and reload the composition without losing stable catalog references.

End-of-day proof:

> A user visually assembles the SEC program, defines a fact type, and produces valid Valang without manually editing source.

## Day 3 — SEC components

Define the contracts first:

```text
sec.bulk-object.v1
sec.cik-candidate.v1
sec.filing-target.v1
sec.filing-document.v1
sec.fact-candidate.v1
```

Then write the minimum components:

1. `sec-bulk-cik-extractor`

   - Streams the bulk SEC object.
   - Extracts normalized ten-digit CIKs.
   - Records source provenance.
   - Emits bounded batches.

2. `sec-cik-deduplicator`

   - Deduplicates deterministically.
   - Uses a stable identity derived from CIK and source digest.
   - Makes retries harmless.

3. `sec-filing-target-planner`

   - Converts CIKs into filing-target work.
   - Applies configured form filters such as `10-K` and `10-Q`.
   - Produces stable target identities.

4. SEC target/fetch worker

   - Routes network access through vproxy/vnet.
   - Enforces the approved SEC host and user-agent policy.
   - Rate-limits requests.
   - Stores raw responses in MinIO.
   - Retries transient failures without duplicating objects.

End-of-day proof:

> A bulk input produces a deterministic, deduplicated queue of SEC filing targets.

## Day 4 — Assemble and run the world

Compose the actual program:

```text
Vreader: SEC bulk object
    ↓
CIK extractor
    ↓
CIK deduplicator
    ↓
filing-target planner
    ↓
parallel target workers
    ↓
Vwriter: raw filing storage
```

Validate:

- Generated NATS topology.
- Contract compatibility.
- Component and service authorization.
- Stable idempotency keys.
- Dead-letter behavior.
- Restart recovery.
- Progress in Vux.
- Raw filings and receipts in MinIO.

## Day 5 — Load and failure testing

Use the real SEC bulk dataset and apply pressure:

- Thousands of CIKs.
- Multiple target-worker replicas.
- Worker termination during processing.
- Network throttling and SEC errors.
- Duplicate envelopes.
- Invalid files.
- Partial writes.
- Service restart.
- World rollback and redeployment.

The week is successful when the same dataset can be run twice without duplicating targets or stored filings.

The most important constraint is scope: tomorrow, “configurable Vwriter/Vreader” means real MinIO read/write behavior through approved profiles. It does not mean finishing every database adapter, every language, or the ideal resident-service lifecycle. Those can follow once the SEC pipeline is moving.