# gumlang

Compiler frontend for Gumpla's declarative investigation language.

The crate currently owns three boundaries:

1. Pest parsing into a source-oriented AST.
2. Frontend validation and lowering into stable component envelopes.
3. Capability analysis for one-block/one-component code generation.

It intentionally does **not** own ClickHouse, Tantivy, browser, filesystem, or
network handles. Those remain native host capabilities exposed through WIT.

## Current frontend pipeline

```text
Gumlang source
    -> parser AST
    -> validation
    -> ProgramIr
    -> per-block compiler (next)
    -> WASM component
```

Every block lowers to one `ComponentIr`. Flow blocks already have a typed plan.
Other block bodies are represented as `ComponentPlan::Pending` until their
block-specific parsers and semantic IRs are implemented. This is explicit on
purpose: opaque text is not mislabeled as a compiled executable plan.

```rust
let program = gumlang::compile_frontend(source)?;
for component in program.components {
    println!("{}: {:?}", component.id.as_str(), component.capabilities);
}
```

## Enforced invariants

- source aliases are unique across source kinds
- component names are unique within a source file
- gazetteer weights are within `0.0..=1.0`
- flow components contain at least one step
- flow step names are unique
- component capabilities are derived from block type, not supplied by source

## Next implementation target

Define the typed `FactPlan` and lower `fact` block bodies out of
`ComponentPlan::Pending`. The plan should contain evidence bindings, joins,
subject/object/value assignments, provenance, confidence inputs, and bounded
host capability calls—never database credentials or direct ambient I/O.
