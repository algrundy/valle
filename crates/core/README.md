# core

`core` contains Virgil's shared, non-deployable mechanisms and validated
contracts. It is deliberately a library, not a service.

The initial boundary is:

- `context`: authenticated tenant and execution scope
- `objects`: immutable content-addressed object references
- `components`: Vact component identity and contracts
- `plans`: typed deployment intent
- `jobs`: fully resolved worker input
- `artifacts`: retrieval and verification ports
- `cache`: verified artifact and compiled-component cache ports
- `runtime`: component execution ports
- `transport`: work delivery and result publication ports
- `policy`: authorization boundary

Storage clients, NATS, Wasmtime, and generated WIT bindings belong in adapter
modules or the `virgil-worker` assembly crate. `core` must not depend on Vact's
demo ABI.

