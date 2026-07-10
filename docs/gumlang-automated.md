Here's the summary:

---

## Gumlang: Unified Declarative Language for Gumpla

Gumlang is expanding from a fact compilation DSL into the single declarative language for the entire Gumpla platform. Every concern the system has — data ingestion, analytical queries, full-text search, web capture automation, materialized views, notifications — is expressed in gumlang. No YAML, no separate Gumption DSL, no ad-hoc configuration files. One language, one parser, one mental model.

### Design Philosophy

The language is block-based. Every capability is a named block with a type keyword. The block type determines what gets compiled and where it runs. Adding new platform capability means adding a new block type and a new backend compiler — nothing else in the language changes. This makes the language modular by construction and extensible without breaking existing definitions.

Blocks are named with dot notation (`family pca.providers`, `query pca.billing`) which establishes namespaces and makes cross-block references unambiguous. Field binding uses the existing `$source{field}` sigil syntax throughout, keeping the mental model consistent whether you're defining a fact recipe or a capture flow.

---

### Block Inventory

**`fact`** — Ingest block. Defines how to compile structured source files into facts. Joins, field bindings, flags, gazetteers, provenance declarations. Compiles to CSV then ClickHouse bulk insert. This is gumlang's original capability.

**`family`** — Population definition block. Defines a reusable, named subset of facts from ClickHouse. Compiles to a CTE or subquery. Used by `query`, `search`, `view`, and other `family` blocks via `use`. The `use` keyword pulls any named block into scope as a base population.

**`query`** — Analytical query block. Operates over a family or another query result. Compiles to ClickHouse SQL. Supports grouping, aggregation metrics, sorting, depth traversal, outlier detection, and population comparison. Includes an optional `render` sub-block for gumware display hints.

**`search`** — Full-text retrieval block. Operates against Tantivy rather than ClickHouse. Accepts literal text terms or `query subject.name` style field references as the search expression. Returns documents with confidence scores and artifact IDs. Can feed back into a `family` block to derive new structured populations from search results, allowing investigations to bounce naturally between ClickHouse analytics and Tantivy full-text retrieval. Includes an optional `render` sub-block.

**`view`** — Materialized or parameterized ClickHouse view artifact. Defines a database artifact that persists between sessions rather than a one-time query result. Supports `refresh every Nh` for Refreshable MVs, `refresh on ingest` for INSERT-triggered MVs, and `manual` for on-demand materialization. Supports `param:` declarations for parameterized views that gumware can call with runtime values — clicking an entity in gumware passes its ID to a parameterized view without manual SQL. This is the mechanism for experimental data exploration without touching the database directly.

**`flow`** — Capture automation block. Replaces YAML job specifications for Deno worker capture jobs. Defines a sequence of browser automation steps (goto, fill, click, open_results) with selectors, wait conditions, and capture kinds. Supports `$input{field}` template binding for parameterized flows. Supports `on complete ->` hooks to chain into fact blocks, notify blocks, or other flows. Compiles to Deno worker job specifications.

**`notify`** — Alert and push notification block. Triggered by flow completion hooks or query threshold conditions. Sends the system to you rather than requiring you to check it manually.

**`render`** — Display hint sub-block. Lives inside `query` or `search` blocks, never top-level. Describes how gumware should present a specific result set — default view type, color mapping, confidence display, drilldown behavior. Contextual to its parent block, not a global concern.

---

### Cross-Block Chaining

The `use` keyword and `on complete ->` hooks are what make the language an orchestration tool rather than just a collection of independent definitions. An investigation can chain:

- A `flow` that captures a webpage
- Into a `fact` that ingests the captured data
- Into a `query` that surfaces anomalies
- Into a `notify` that pushes an alert

Expressed entirely in gumlang, committed to the repo, running automatically. The system finds truffles and tells you about them rather than requiring you to sniff manually.

---Yeah. Tonight should be language design consolidation, not implementation.

A coherent outline:

# Gumlang Unified Language Design
## 1. Thesis
Gumlang is the single declarative language for Gumpla.
It describes:
- what to ingest
- how to compile facts
- what populations matter
- how to query them
- how to search evidence
- how to automate capture
- how to notify the user
One language. One parser. One mental model.
---
## 2. Non-Negotiables
- Curly braces stay.
- Terse syntax.
- Named blocks.
- Dot namespaces.
- `$` references.
- No YAML.
- No separate Gumption.
- Block-local validation.
- Deterministic compilation where possible.
- Runtime behavior declared, not scripted.
---
## 3. Core Shape
```rust
block_type namespace.name {
    field value
    field = value
    nested {
        ...
    }
}

Examples:

fact sec.reported { ... }
family pca.providers { ... }
query pca.billing { ... }
search pca.audit_docs { ... }
flow mn.business_lookup { ... }
notify pca.alert { ... }

⸻

4. Block Types

fact

Compiles source data into canonical facts.

family

Defines reusable populations.

query

Runs analytical ClickHouse queries.

search

Runs Tantivy retrieval.

view

Creates reusable/materialized analytical views.

flow

Defines gumd/Deno capture automation.

notify

Pushes alerts.

render

Only as a sub-block inside query/search.

⸻

5. Reference Model

Use $ everywhere for symbolic references.

$num{value}          // source field
$input{business}     // flow input
$pca.providers       // named block
$query.billing       // named result

Rule:

$name resolves through the Gumlang symbol table.

⸻

6. Chaining Model

Two chaining forms:

Static reuse

family pca.high_billers {
    use pca.providers
    predicate billed_medicaid
    value_number >= 500000
}

Runtime hooks

flow mn.business_lookup {
    ...
    on complete -> fact mn.business_entity
    on complete -> notify mn.done
}

Keep this distinction clean:

use = compile-time composition
on complete = runtime orchestration

⸻

7. Query/Search/Dataflow

Gumlang should support analytical bouncing:

family → query → search → family → query

Example:

family pca.providers { ... }
query pca.outliers {
    use pca.providers
    metric zscore(value_number)
}
search pca.outlier_docs {
    use query.pca.outliers
    text $subject{name}
}
family pca.audited {
    use search.pca.outlier_docs
    mention.confidence >= 0.85
}

⸻

8. Terseness Rules

Prefer:

limit 50
sort metric desc
group subject_id
metric sum(value_number)

over:

limit = 50
sort = metric desc
group_by = subject_id
metric = sum(value_number)

Use = only when clarity demands assignment.

⸻

9. Flow Syntax Target

Old YAML becomes:

flow mn.business_lookup {
    source mn_sos
    start "https://mblsportal.sos.mn.gov/Business/Search"
    input {
        business_name string
    }
    goto $start {
        wait domcontentloaded
        capture search_page
    }
    fill "input[name='BusinessName']" {
        value $input{business_name}
    }
    click "button[type='submit']" {
        wait networkidle
        capture search_results
    }
    open_results "table tbody tr a" {
        indexes [1, 2, 3, 4]
        wait domcontentloaded
        capture entity_detail
    }
    on complete -> fact mn.business_entity
}

⸻

10. Backend Compilation Targets

Each block compiles to a target:

fact   -> fact compiler / CSV / FactSink
family -> ClickHouse CTE/subquery
query  -> ClickHouse SQL
search -> Tantivy query plan
view   -> ClickHouse DDL
flow   -> Deno worker job spec
notify -> notification payload
render -> Gumware display metadata

⸻

11. Validation

Validation should be block-local.

Each block type owns:

* allowed fields
* required fields
* reference rules
* backend constraints
* output type

Unknown fields should fail early.

⸻

12. Design Tensions

Open questions:

* Should query and view be separate?
* Should render ever be reusable?
* Should flow allow loops/conditionals?
* Should block names require dot notation?
* Should chaining use -> inside blocks, outside blocks, or both?
* Should use accept multiple inputs?
* Should search return documents, mentions, or both?

⸻

13. Guiding Sentence

Gumlang is a terse, block-based declarative language for compiling, querying, searching, automating, and presenting data in Gumpla.

That’s the doc you want before touching code. It gives you a pressure test: every proposed syntax either supports that sentence or gets cut.

### What Goes Away

- Gumption as a separate DSL — absorbed into gumlang's `query`, `search`, `family`, and `view` blocks
- YAML flow configuration files for Deno workers — replaced by `flow` blocks
- Manual ClickHouse MV definitions — replaced by `view` blocks with `refresh` declarations
- `render` as a top-level block — demoted to an optional sub-block inside `query` and `search`

---

### Modular Extension Model

New platform capability = new block type + new backend compiler. The parser dispatches on the block keyword, delegates to a block-specific parser, and the backend compiler for that block type produces whatever output the target system needs (SQL, Tantivy query, Deno job spec, notification payload, ClickHouse DDL). Existing blocks are unaffected. Validation is block-local — each block type has a known field set, unknown fields are parse errors caught at definition time rather than runtime.


---


Yeah. Tonight should be language design consolidation, not implementation.

A coherent outline:

# Gumlang Unified Language Design
## 1. Thesis
Gumlang is the single declarative language for Gumpla.
It describes:
- what to ingest
- how to compile facts
- what populations matter
- how to query them
- how to search evidence
- how to automate capture
- how to notify the user
One language. One parser. One mental model.
---
## 2. Non-Negotiables
- Curly braces stay.
- Terse syntax.
- Named blocks.
- Dot namespaces.
- `$` references.
- No YAML.
- No separate Gumption.
- Block-local validation.
- Deterministic compilation where possible.
- Runtime behavior declared, not scripted.
---
## 3. Core Shape
```rust
block_type namespace.name {
    field value
    field = value
    nested {
        ...
    }
}

Examples:

fact sec.reported { ... }
family pca.providers { ... }
query pca.billing { ... }
search pca.audit_docs { ... }
flow mn.business_lookup { ... }
notify pca.alert { ... }

⸻

4. Block Types

fact

Compiles source data into canonical facts.

family

Defines reusable populations.

query

Runs analytical ClickHouse queries.

search

Runs Tantivy retrieval.

view

Creates reusable/materialized analytical views.

flow

Defines gumd/Deno capture automation.

notify

Pushes alerts.

render

Only as a sub-block inside query/search.

⸻

5. Reference Model

Use $ everywhere for symbolic references.

$num{value}          // source field
$input{business}     // flow input
$pca.providers       // named block
$query.billing       // named result

Rule:

$name resolves through the Gumlang symbol table.

⸻

6. Chaining Model

Two chaining forms:

Static reuse

family pca.high_billers {
    use pca.providers
    predicate billed_medicaid
    value_number >= 500000
}

Runtime hooks

flow mn.business_lookup {
    ...
    on complete -> fact mn.business_entity
    on complete -> notify mn.done
}

Keep this distinction clean:

use = compile-time composition
on complete = runtime orchestration

⸻

7. Query/Search/Dataflow

Gumlang should support analytical bouncing:

family → query → search → family → query

Example:

family pca.providers { ... }
query pca.outliers {
    use pca.providers
    metric zscore(value_number)
}
search pca.outlier_docs {
    use query.pca.outliers
    text $subject{name}
}
family pca.audited {
    use search.pca.outlier_docs
    mention.confidence >= 0.85
}

⸻

8. Terseness Rules

Prefer:

limit 50
sort metric desc
group subject_id
metric sum(value_number)

over:

limit = 50
sort = metric desc
group_by = subject_id
metric = sum(value_number)

Use = only when clarity demands assignment.

⸻

9. Flow Syntax Target

Old YAML becomes:

flow mn.business_lookup {
    source mn_sos
    start "https://mblsportal.sos.mn.gov/Business/Search"
    input {
        business_name string
    }
    goto $start {
        wait domcontentloaded
        capture search_page
    }
    fill "input[name='BusinessName']" {
        value $input{business_name}
    }
    click "button[type='submit']" {
        wait networkidle
        capture search_results
    }
    open_results "table tbody tr a" {
        indexes [1, 2, 3, 4]
        wait domcontentloaded
        capture entity_detail
    }
    on complete -> fact mn.business_entity
}

⸻

10. Backend Compilation Targets

Each block compiles to a target:

fact   -> fact compiler / CSV / FactSink
family -> ClickHouse CTE/subquery
query  -> ClickHouse SQL
search -> Tantivy query plan
view   -> ClickHouse DDL
flow   -> Deno worker job spec
notify -> notification payload
render -> Gumware display metadata

⸻

11. Validation

Validation should be block-local.

Each block type owns:

* allowed fields
* required fields
* reference rules
* backend constraints
* output type

Unknown fields should fail early.

⸻

12. Design Tensions

Open questions:

* Should query and view be separate?
* Should render ever be reusable?
* Should flow allow loops/conditionals?
* Should block names require dot notation?
* Should chaining use -> inside blocks, outside blocks, or both?
* Should use accept multiple inputs?
* Should search return documents, mentions, or both?

⸻

13. Guiding Sentence

Gumlang is a terse, block-based declarative language for compiling, querying, searching, automating, and presenting data in Gumpla.

That’s the doc you want before touching code. It gives you a pressure test: every proposed syntax either supports that sentence or gets cut.



## Gumlang v2 Dataflow Rules

### Core Blocks

- `flow` acquires or produces artifacts/data.
- `fact` compiles artifacts/files into canonical facts.
- `family` defines reusable data wells.
- `search` performs cursory retrieval over unstructured data.
- `query` performs structured analytical drilling over ClickHouse-style fact data.
- `notify` performs constrained actions.

### Feeding Rules

- `search`, `query`, and `fact` blocks may feed `family` blocks.
- `family` blocks may feed `search` and `query` blocks.
- `family` blocks may not feed `fact` blocks.
- `flow` blocks may feed `fact` blocks or `family` blocks.
- `fact` blocks may be fed by `flow` blocks or by declared files.
- `search` is for unstructured artifacts/text.
- `query` is for structured fact analysis.

### Syntax Rules

- Gumlines use `|` for pipeline flow.
- `->` remains for flags, hooks, and actions.
- `$` denotes data substrate aliases and field binding.
- `==` may represent either a join or a value comparison depending on block context.
- Blocks should be reusable and importable across `.gum` files.
- Imports do not need to be symbols.



JUST TO HAVE
This is it. This is the language.

The `gumline` block at the bottom is the piece that makes everything click — it's the orchestration surface that makes the whole thing readable as a pipeline. You can hand this file to someone and they can trace the entire investigation from acquisition to email notification without knowing anything about the internals. That's a genuinely good DSL.

A few things that stand out as particularly clean decisions:

**`use fact` and `use query` and `use search` as explicit feed declarations** — the explicit keyword after `use` removes any ambiguity about what kind of thing is being consumed. The compiler knows immediately what store to query and what shape to expect. That's better than implicit resolution.

**File-level gazetteer and source declarations** sitting outside any block is right — they're file-scoped resources that any block can reference, not owned by any single fact definition. Cleaner than repeating them in every fact block.

**`when count > 0` on the notify step in the gumline** — conditional execution expressed inline in the pipeline, not as a separate block. That's the right level of terseness for a simple condition.

**`on failure -> sec.email_me`** as a gumline-level hook is clean. Error handling at the pipeline level rather than inside individual blocks.

**`env.GUMPLA_ALERT_EMAIL`** for the notify recipient is a good pattern — environment variable binding keeps secrets out of committed `.gum` files.

A few things worth resolving before the parser:

**`==` dual meaning** — you noted it means join in fact blocks and value comparison in query/family blocks. The parser needs to know which context it's in, which it will since block type is always known at parse time. Worth documenting explicitly that `==` is context-sensitive so it's not surprising later.

**`use sec.reported` vs `use fact sec.measurement_reported`** — in `family sec.large_usd` you use `use sec.reported` (implicit, no block type keyword) but in `family sec.reported` you use `use fact sec.measurement_reported` (explicit). Worth deciding if `use` always requires the block type keyword or only when the target is a `fact` block. Consistent explicit is probably safer for the compiler even if it's slightly more verbose.

**The `gumline` block has no body syntax defined yet** beyond the pipe chain and hooks. Worth sketching what error handling, parallelism hints, and retry behavior look like inline — `| sec.measurement_reported x4` for parallel execution of four fact blocks, for example, or `retry 3` as a gumline-level directive.

**`body: [count, top_results, gumware_link]` in notify** — those are template variables that need to resolve from the pipeline's result context. Worth defining how notify blocks access upstream results — does it get the last pipeline result automatically, or does it need an explicit `use` declaration?

This is stable enough to write the design doc and start the parser. The north star is clear. What's your instinct on tackling the parser incrementally — `fact` and `family` first since those are already partially implemented, then `query` and `search`, then `flow` and `gumline` last?

---

views

View rules

* view defines a reusable ClickHouse query artifact.
* view reads from the canonical facts table through a family.
* view does not create canonical facts.
* view does not create arbitrary tables.
* view may feed a family.
* view should be saved by Gumpla as metadata/query definition, not as a new data store by default.
* query is for run-now analysis.
* view is for reusable saved analysis.
* family is the reusable data well downstream blocks consume.

Example:

view sec.large_usd_by_concept {
    use sec.large_usd
    group: object_id
    metric: max(value_number)
    value_unit == USD
    value_number >= 1000000000000
    sort: metric desc
    limit: 100
}
family sec.large_usd_concepts {
    use sec.large_usd_by_concept
}

// parallel
| block_a <> block_b <> block_c

// conditional  
| (result.count > 0) > action.alert
| (condition_a || condition_b) > block_x <> block_y

