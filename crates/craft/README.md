# Craft

Craft coordinates canonical fact derivation from sealed Parquet candidate sets.

## Shared tenant context

Craft imports the authoritative shared types directly:

```rust
use proto::tenant::context::{ExecutionContext, TenantContext, TenantId};
```

It does not define local tenant identity or execution-context types.

`CraftContext` combines the shared `ExecutionContext` with Craft's
least-privilege `PrivateStorageCapability`. It rejects:

- a public execution context paired with a private capability;
- a private execution context without a capability;
- a capability issued for a different tenant context;
- private candidate objects outside the tenant candidate bucket.

The shared context owns tenant identity, cell routing, authorization revision,
execution ID, trace ID, and deadline. The Craft capability owns only Craft's
ClickHouse and MinIO credential references and storage targets.

Candidate catalog keys include the proto context's cell and tenant identity.
Identical candidate IDs can therefore exist in different tenants without being
visible across contexts. Fact commits and Tweak work preserve the complete
context rather than reducing it to a tenant string.

## Tests

- `tenant.rs`: context/capability agreement and public/private derivation.
- `candidates.rs`: context-bound lookup, ID collisions, bucket and size checks.
- `actors.rs`: shutdown errors, replay idempotency, and context-bound state.

Run `cargo test --workspace` from the workspace root.

