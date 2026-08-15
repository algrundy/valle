# Component-oriented system contract

The grammar owns only declaration structure. Rust lowering owns types, and validation owns cross-declaration meaning. Compilation produces deterministic, BLAKE3-bound, serde-compatible manifests and never executes component code.

## Fact component runtime contract

A `type: fact` component derives canonical facts from durable state. Its host should expose semantic readers and a canonical fact writer instead of raw database connections. Implementations are expected to be idempotent, retain source provenance, avoid destructive evidence mutation, and emit their event only after the fact is committed.

Virlang enforces the static part of this boundary by requiring all fact components to declare non-implicit input, output, read, and write surfaces.

## Typed subsystem folders

Bindings use `folder/component@version`. The compiler verifies that the folder matches the component's declared type, the component exists, and its version matches. This keeps the file-like organization discussed by the language design without adding `lane`, `authority`, `projector`, or `fact` declarations.
