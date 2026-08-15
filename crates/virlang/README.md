# Virlang

Virlang is a small Rust compiler for reusable Virgil system definitions. It preserves the original `kind name { field: value }` visual style and deliberately has only two top-level nouns:

- `component` describes a reusable implementation contract.
- `subsystem` assembles versioned components into a deployable capability.

Components are typed as `worker`, `fact`, `authority`, or `projection`. A subsystem references them through matching typed folders (`workers/`, `facts/`, `authorities/`, and `projections/`). The folders are organization and validation, not additional declaration kinds.

Facts are ordinary components with a stronger contract. They must declare `accepts`, `emits`, `reads`, and `writes`, allowing the runtime to provide controlled fact readers/writers, provenance, idempotency, and commit-before-emit semantics without embedding a second fact language in Virlang.

```rust
use virlang::{compile, CompileOptions, LanguageProfile};

let manifest = compile(source, CompileOptions::system(LanguageProfile::Virgil))?;
```

See `examples/municipal-finance.vir` for a complete example. Run `cargo test` to build and verify the crate.
