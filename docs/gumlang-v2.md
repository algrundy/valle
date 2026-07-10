# Gumlang v2 Language Specification

> Version: 0.2.0-draft  
> Status: Design — subject to change  
> Part of the Gumpla Platform

---

## Overview

Gumlang is the unified declarative language for the Gumpla platform. Every concern the system has — data ingestion, analytical queries, full-text search, web capture automation, materialized views, result comparison, and external action delegation — is expressed in gumlang.

There is no separate query language, no YAML job configuration, no ad-hoc configuration files. One language, one parser, one mental model.

---

## Design Philosophy

### Block-Based

The language is block-based. Every capability is a named block with a type keyword. The block type determines what gets compiled and where it runs. Adding new platform capability means adding a new block type and a new backend compiler — nothing else in the language changes.

### Modular and Composable

Blocks are named with dot notation (`query tsp.blackrock_contracts`, `flow sec.q1_2025`). This establishes namespaces and makes cross-block references unambiguous. Blocks are reusable and importable across `.gum` files.

### Declarative Throughout

Gumlang is declarative. Imperative logic is delegated to external scripts via the `action` block. The language describes *what* to do, not *how* to do it.

### Extend by Addition

New platform capability = new block type + new backend compiler. Existing blocks are unaffected. The grammar gains a new keyword and a new field set. Nothing else changes.

---

## Source Declarations

Source declarations appear at the top of a `.gum` file and are file-scoped. All blocks in the file may reference them.

```
// Structured source — file with headers (TSV, CSV)
#{alias}[path/to/file.txt]

// Unstructured source — URL, WARC, PDF, webpage
~{alias}[https://example.com/{subject.cik}]

// Symbols file — compile-time constants
@{symbols}[./symbols/predicates.gum]
```

### Field Binding

```
$source{field}        // runtime binding — value from source row
$SYMBOL               // compile-time constant — value from symbols file
```

### Gazetteers

Gazetteers are domain-specific word lists that contribute to NER enrichment and confidence scoring. They are declared at file scope and apply to all blocks in the file, or inline within a specific block.

```
+[./gazetteers/legislators.txt, 0.9]
+[./gazetteers/financial_terms.txt, 0.6]
+[./gazetteers/general_entities.txt, 0.3]
```

The second argument is the confidence weight — how much a gazetteer match contributes to a fact's confidence score. Higher weights for curated domain-specific lists, lower for broad general lists.

---

## Block Inventory

Gumlang has seven top-level block types. Each has a single clear responsibility.

| Block | Responsibility | Backend |
|---|---|---|
| `fact` | Ingest structured source files into canonical facts | ClickHouse insert |
| `query` | Structured analytical analysis | ClickHouse SQL |
| `search` | Full-text retrieval | Tantivy |
| `compare` | Parallel result set comparison | ClickHouse SQL |
| `view` | Saved reusable query artifact | ClickHouse MV / metadata |
| `flow` | Web capture automation | gumitm / Deno worker |
| `action` | External script / binary delegation | OS process |

---

## Sub-Blocks

Sub-blocks modify the behavior of their parent block. They are never top-level.

| Sub-block | Available In | Purpose |
|---|---|---|
| `filter` | `query`, `search`, `compare` | Narrows result set — compiles to WHERE clause |
| `tee` | `query`, `search`, `compare` | Conditionally routes result subsets to other blocks |
| `render` | `query`, `search`, `compare` | Gumware display hints for this result set |
| `outliers` | `query` | Statistical outlier detection |
| `step` | `flow` | Individual browser automation step |

---

## Block Reference

### `fact`

Defines how structured source files compile into canonical facts. Joins, field bindings, flags, gazetteers, and provenance declarations.

```
#{num}[sec/2025/q1/num.txt]
#{sub}[sec/2025/q1/sub.txt]
#{tag}[sec/2025/q1/tag.txt]

fact measurement.sec_reported {
    subject:      company  "sec_company:{$sub{cik}}"  $sub{name}
    predicate:    reported
    object:       financial_concept  "sec_concept:{$num{tag}}:{$num{version}}"  $tag{tlabel}

    value_number: $num{value}
    value_unit:   $num{uom}
    value_date:   $num{ddate}
    props:        [$num{qtrs}, $num{segments}, $num{coreg}]

    provenance:   [$num, $sub, $tag]

    // joins — == denotes field equality between sources
    $num{adsh}    == $sub{adsh}
    $num{tag}     == $tag{tag}
    $num{version} == $tag{version}

    // flags — evaluated at ingest time
    // regex match
    flag -> value_number  ^[0-9]{12,}
    // condition
    flag -> segments      !empty
    flag -> qtrs          !(1|2|3|4|8|12)

    // inline gazetteers
    +[./gazetteers/sec_companies.txt, 0.9]
}
```

**Fields:**

- `subject` — entity type, entity ID template, display name
- `predicate` — relationship verb
- `object` — optional target entity
- `value_number`, `value_string`, `value_unit`, `value_date` — typed values
- `props` — array of additional contextual fields
- `provenance` — list of contributing source aliases, maps to MinIO keys
- `==` — join condition between two source fields
- `flag ->` — ingest-time flag rule

**Unstructured enrichment (when `~` sources are declared):**

- `mentions` — NER organizations extracted from unstructured source
- `sentiment` — zero-shot sentiment classification
- `stance` — directed stance classification with explicit labels

---

### `query`

Structured analytical query against ClickHouse. Supports filtering, grouping, aggregation, outlier detection, and conditional result routing.

```
query tsp.blackrock_contracts {
    use tsp.contract_awards

    filter {
        subject.id like "org:blackrock%"
        value_number >= 1000000000
        value_date >= 2020-01-01
    }

    group:  value_date
    metric: sum(value_number) as total_awarded
    metric: count() as contract_count
    sort:   total_awarded desc
    limit:  100

    outliers {
        metric:    total_awarded
        method:    zscore
        threshold: 2.5
    }

    tee {
        total_awarded >= 5000000000 -> search tsp.large_contract_docs
        total_awarded <  5000000000 -> query  tsp.small_contract_detail
    }

    render {
        view:            timeline
        title:           "BlackRock TSP contract awards over time"
        show_confidence: true
        drilldown:       true
    }
}
```

**Fields:**

- `use` — reference to another block whose results feed this query
- `filter` — sub-block, compiles to WHERE clause
- `group` — GROUP BY field
- `metric` — aggregation expression with alias
- `sort` — ORDER BY field and direction
- `limit` — result count cap
- `outliers` — sub-block for statistical outlier detection
- `tee` — sub-block for conditional result routing
- `render` — sub-block for gumware display hints

---

### `search`

Full-text retrieval against Tantivy. Returns documents with confidence scores and artifact IDs for downstream enrichment.

```
search tsp.board_member_docs {
    use tsp.frtib_appointments

    index: documents
    text:  ["BlackRock", "investment manager", "fiduciary"]
    query: $subject{name}

    filter {
        mention.confidence >= 0.85
        source in [frtib_gov, sec_edgar, congress_gov]
    }

    limit_per_subject: 10

    tee {
        mention.confidence >= 0.95 -> query tsp.high_confidence_mentions
        mention.confidence <  0.95 -> query tsp.low_confidence_mentions
    }

    render {
        view:  document_list
        title: "FRTIB board member document mentions"
    }
}
```

**Fields:**

- `use` — reference block whose subjects drive the search
- `index` — Tantivy index to search against
- `text` — literal search terms
- `query` — field reference used as dynamic search query
- `filter` — sub-block, refines results
- `limit_per_subject` — max documents returned per subject entity
- `tee` — sub-block for conditional routing
- `render` — sub-block for gumware display hints

---

### `compare`

Consumes two parallel result sets and compares them. Designed to sit downstream of parallel `<>` execution in a gumline.

```
compare tsp.contract_donation_overlap {
    left:  query tsp.blackrock_contracts
    right: query tsp.blackrock_donations

    by:   subject_id
    emit: [shared, only_left, only_right]

    filter {
        shared.value_number >= 1000000000
    }

    tee {
        shared    -> search tsp.overlap_docs
        only_left -> query  tsp.uninvestigated_contracts
    }

    render {
        view:            split_table
        title:           "BlackRock contracts vs donations overlap"
        show_confidence: true
    }
}
```

**Fields:**

- `left`, `right` — the two result sets to compare, referencing named blocks
- `by` — field to join on for comparison
- `emit` — which populations to produce (`shared`, `only_left`, `only_right`)
- `filter` — sub-block, applied after comparison
- `tee` — sub-block for conditional routing per population
- `render` — sub-block for gumware display hints

---

### `view`

Defines a saved, reusable ClickHouse query artifact. Unlike `query`, a `view` persists between sessions as metadata stored by Gumpla. It does not create new tables — it is a named, reusable query definition that can be materialized on demand or on schedule.

```
view tsp.contract_renewal_pattern {
    use tsp.blackrock_contracts

    filter {
        value_unit == USD
    }

    group:   value_date
    metric:  sum(value_number) as total_awarded
    metric:  count() as contract_count
    sort:    value_date asc

    refresh: every 24h
    // or: refresh: on_ingest
    // or: refresh: manual
}

// Parameterized view — gumware passes runtime values
view tsp.entity_profile {
    param: $subject_id

    use tsp.contract_awards
    subject_id == $subject_id
    depth: 2

    refresh: manual
}
```

**Fields:**

- `use` — base data source block
- `filter` — sub-block, compiles to WHERE clause
- `group`, `metric`, `sort` — aggregation and ordering
- `refresh` — materialization schedule (`every Nh`, `on_ingest`, `manual`)
- `param` — declares a runtime parameter injectable from gumware

---

### `flow`

Defines a web capture automation job. Compiles to gumitm / Deno worker job specifications. Each step is a browser automation action.

```
flow tsp.frtib_board_capture {
    source:   frtib_gov
    kind:     web_capture
    url:      "https://www.frtib.gov/about-us/board-members/"
    timeout:  20000ms
    settle:   500ms

    step open_page {
        action:  goto
        wait:    networkidle
        capture: board_members_page
    }

    step capture_bios {
        action:   open_results
        selector: ".board-member-link"
        indexes:  [1, 2, 3, 4, 5]
        wait:     domcontentloaded
        capture:  board_bio
    }

    on complete -> fact tsp.board_member
    on complete -> fact tsp.board_appointment
    on failure  -> action tsp.notify_failure
}
```

**Fields:**

- `source` — named data source identifier
- `kind` — acquisition type (`web_capture`, `bulk_download`)
- `url` — target URL, supports `{field}` template substitution
- `timeout`, `settle` — timing controls
- `step` — sub-block, individual browser automation action
- `on complete ->` — hook to trigger downstream blocks on success
- `on failure ->` — hook to trigger on failure

**Step actions:** `goto`, `fill`, `click`, `open_results`, `wait`

---

### `action`

Delegates to an external script, binary, or CLI process. Gumlang passes pipeline context as arguments or environment variables and checks the exit code. The implementation language is irrelevant — shell, Python, Rust binary, anything.

```
action tsp.notify_findings {
    run:  "./scripts/notify_email.sh"
    args: [$result{count}, $result{top_subject_ids}]
    env: {
        GUMPLA_ALERT_EMAIL: env.GUMPLA_ALERT_EMAIL
        GUMPLA_TOKEN:       env.GUMPLA_TOKEN
    }
    on success -> done
    on failure -> action tsp.notify_failure
}
```

**Fields:**

- `run` — path to executable
- `args` — ordered argument list, supports field bindings
- `env` — environment variables to pass, supports `env.VAR` for host environment passthrough
- `on success ->`, `on failure ->` — hooks

---

### `gumline`

Orchestrates blocks into a named pipeline. Supports sequential execution with `|` and parallel execution with `<>`. Hooks handle failure at the pipeline level.

```
gumline tsp.blackrock_investigation {
    // sequential
    flow tsp.frtib_board_capture
    | fact tsp.board_member
    | fact tsp.board_appointment

    // parallel then compare
    | query tsp.blackrock_contracts <> query tsp.blackrock_donations
    | compare tsp.contract_donation_overlap

    // continue sequential
    | search tsp.overlap_docs
    | action tsp.notify_findings when result.count > 0

    on failure -> action tsp.notify_failure
}
```

**Operators:**

- `|` — sequential, output of left feeds input of right
- `<>` — parallel, both execute concurrently, outputs collected before next step

**Conditional execution:**

- `when condition` — inline condition on a step, step is skipped if false

---

## Symbols

Symbols files define compile-time constants that eliminate magic strings across `.gum` files. Declared once, imported anywhere.

```
// symbols/predicates.gum
symbols {
    FILED            = "filed"
    REPORTED         = "reported"
    DONATED_TO       = "donated_to"
    AWARDED_CONTRACT = "awarded_contract"
    MANAGES          = "manages"
    SERVES_ON        = "serves_on"
    EMPLOYED_BY      = "employed_by"
}
```

Import and use:

```
@{sym}[./symbols/predicates.gum]

fact tsp.board_member {
    subject:   person "tsp_board:{$bio{name}}" $bio{name}
    predicate: $sym{SERVES_ON}
    object:    organization "org:frtib" "FRTIB"
}
```

---

## Feeding Rules

These rules govern which blocks may feed which other blocks. Violations are caught at parse time.

| Producer | May Feed |
|---|---|
| `flow` | `fact`, `query`, `search` |
| `fact` | `query`, `search` |
| `query` | `query`, `search`, `compare`, `view`, `action` |
| `search` | `query`, `search`, `compare`, `action` |
| `compare` | `query`, `search`, `action` |
| `view` | `query`, `search` |

**Rules:**

- `fact` blocks may not feed other `fact` blocks directly
- `flow` blocks may not feed `view` blocks directly
- No block may feed itself (no recursion)
- `compare` requires exactly two input blocks

---

## File Organization Convention

One top-level acquisition concern per file. Compose via `gumline`.

```
flows/
  sec_q1_2025.gum
  tsp_frtib_board.gum
  tsp_usaspending_contracts.gum

facts/
  sec_measurement_reported.gum
  sec_identity_company.gum
  tsp_board_member.gum
  tsp_contract_award.gum

investigations/
  tsp_blackrock.gum       // queries, searches, compares, views
  tsp_blackrock_line.gum  // gumline composing the investigation

symbols/
  predicates.gum
  entity_types.gum

gazetteers/
  legislators.txt
  financial_terms.txt
  sec_companies.txt
```

---

## Backend Compilation Targets

Each block type compiles to a specific backend output.

| Block | Compiles To |
|---|---|
| `fact` | CSV artifact → ClickHouse bulk insert |
| `query` | ClickHouse SQL |
| `search` | Tantivy query |
| `compare` | ClickHouse SQL with set operations |
| `view` | ClickHouse MV DDL or saved query metadata |
| `flow` | gumitm step instruction set / Deno worker job spec |
| `action` | OS process invocation |
| `gumline` | Execution plan with sequential and parallel scheduling |

---

## Versioning

This document describes gumlang v2. The gumlang v1 fact compilation syntax (`#{source}[path]`, `fact block`, `$source{field}` bindings, `==` joins, `flag ->` rules) is preserved and extended in v2. Existing v1 `.gum` files are valid v2 files.
