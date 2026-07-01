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
