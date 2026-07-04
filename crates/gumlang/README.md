# gumlang

Thin runtime parser/planner for Gumpla fact recipes.

Goals:

- runtime parsing, no proc macros
- terse gumlang source
- directive dispatch instead of a token enum pipeline
- parse into small meaningful structs, not an enum-heavy AST
- preserve raw surface text for diagnostics/fallback execution
- compile into both:
  - executable boxed `FnOnce` steps for quick runtime execution
  - inspectable `PlanInstruction` records suitable for SQLite storage
- keep DB/ClickHouse/SQLite handles out of this crate

Run:

```bash
cargo test
cargo run --example inspect
```

## Current execution model

Gumlang now treats joins as fact evidence bindings, not as enriched-dataset output.

Facts no longer declare driver sources explicitly. Gumlang infers the driver from evidence references and joins:

```gum
fact measurement.sec_reported {
    subject: company "sec_company:{$sub{cik}}" $sub{name}
    object: financial_concept "sec_concept:{$num{tag}}:{$num{version}}" $tag{tlabel}
    value_number: $num{value}

    $num{adsh} == $sub{adsh}
    $num{tag} == $tag{tag}
    $num{version} == $tag{version}
}
```

Execution streams the driver source, resolves joined evidence rows through `SourceProvider::lookup_source`, evaluates assignments, and emits one fact-ledger `FactRecord` through `FactSink`.

This keeps physical file concerns in gumpla-pad while gumlang owns the semantic fact zipper. Everything is emitted as a fact row; entity identity, relations, measurements, mentions, and signals are all fact families.
