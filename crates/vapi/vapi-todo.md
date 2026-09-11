# VAPI TODO

This tracks the work needed to make VAPI the reliable boundary between Vux,
VGate, Valang, and Valled. The production component inventory comes from
VGate; VAPI must not grow another component registry.

## Current boundary

- Vux sends drawings (`Composition`) to `ComposerService`.
- VAPI fetches current signed releases from VGate and projects the builder catalog.
- VAPI validates and lowers drawings into Valang.
- Valled accepts authoritative submissions and owns deployment.
- VGate owns release identity, availability, policy, and signed metadata.
- Composition drafts are currently in memory. That is demo-only behavior.

## P0 — finish the Vux catalog contract

- Extend `CatalogEntry` with all relevant signed metadata so Vux never infers it:
  - component id, current version, and tags;
  - artifact/runtime kind (`wasm_component` or `oci_service`) once Sact exists;
  - port description and `multiple` cardinality;
  - configuration default value, `sensitive`, and apply mode;
  - registry update time once VGate exposes it.
- Keep `CatalogEntry.ref` opaque and stable. Vux stores but never parses it.
- Document `Port.carries` as an exact contract identity, not presentation text.
- Preserve human text separately as port `label` and `description`.
- Regenerate Vux protobuf TypeScript after protobuf changes; never edit it manually.
- Test that every catalog field originates from the VGate release.
- Fail closed on duplicate current catalog references. VGate already constrains them.

## P0 — remove unsafe demo behavior

- Production Vux must not silently use a local catalog when VAPI/VGate is down.
  Show unavailable state and disable planning/deployment.
- If offline demo mode remains, require an explicit build flag, visibly mark it,
  make it non-deployable, and keep its data under test/demo fixtures.
- Return structured gRPC details for catalog/release unavailable, catalog changed,
  invalid setting/port, and deployment unavailable. Vux must not parse prose.
- Bound VGate connect and total request time. Keep failure closed.
- Measure VGate latency, status, timeout, invalid response, and catalog size.
  Never log tokens or sensitive configuration values.

## P0 — make catalog lookup space/principal aware

- Stop ignoring `GetCatalogRequest.space_id`.
- Authenticate the Vux caller. VAPI's shared VGate token is not user identity.
- Ask VGate for the principal-and-space-visible catalog, or forward a signed
  internal principal assertion once that contract is designed.
- Apply status/channel/visibility policy before returning entries.
- Cache only by `(principal, space, catalog digest)` with a short TTL; never use
  one global cached catalog across users.
- Test that private components cannot leak between spaces or principals.

## P0 — port-accurate validation

- Edge identity is `(from_symbol, from_port, to_symbol, to_port)`.
- Permit multiple edges between the same symbols when port pairs differ.
- Require port names when an endpoint has multiple choices. Omitted sole ports
  remain backwards-compatible.
- Require exact output/input contract equality.
- Enforce input cardinality: a non-`multiple` input has one incoming edge.
- Validate duplicate ports, dangling endpoints, self-links, cycles, unavailable
  releases, unknown configuration, and configuration types.
- Mirror checks in Vux for feedback, but keep VAPI authoritative.
- Add table-driven tests for multi-port nodes, distinct same-node edges,
  mismatches, exhausted inputs, cycles, and omitted sole ports.

## P1 — durable composition storage

- Replace the in-memory `ComposerStore` with the user PostgreSQL database.
- Scope all reads/writes by principal and space.
- Retain `base_revision` optimistic concurrency.
- Store composition and layout separately but transactionally.
- Record the catalog digest used by the last plan/deployment.
- Editing a draft must never mutate the meaning of a running deployment.
- Add list, rename, archive, and history without abusing Valled deployment tables.

## P1 — fact-builder contract

- A fact definition belongs to one fact component selection. Its stable link is
  the symbol's `catalog_ref`; do not create a global untyped fact record.
- The selected component's signed configuration schema defines what users author.
  Validate values against that exact release schema.
- Add configuration kinds only when real components need them. Prefer explicit
  structured types over arbitrary JSON Valang cannot deterministically lower.
- For nested definitions, use a versioned protobuf message or versioned schema
  referenced by the release; never hide a second language in a string setting.
- Pin the resolved fact release in planned/committed Valang.
- Changing fact components must revalidate values; incompatible values cannot
  silently carry over.
- Test two fact components with different schemas and cross-schema rejection.

## P1 — plan/catalog safety

- Preserve the catalog digest used to plan a drawing.
- Detect catalog changes between load, plan, and commit and require re-planning.
- Keep expected composition digest and idempotent request keys.
- Never let client component ids/versions bypass `catalog_ref` resolution.
- Valled must reauthorize resolved releases during authoritative deployment;
  VAPI validation is not the final supply-chain gate.

## P1 — fact and composition APIs

- List/load/save/archive fact-definition revisions and show which worlds use them.
- Keep user-authored definitions separate from compiled evidence-bearing values.
- Use stable ids/revisions; never make links or history depend on display names.

## P2 — operational hardening

- Add VGate ETag/catalog-digest support and bounded cache invalidation.
- Distinguish process health from VGate, PostgreSQL, and Valled readiness.
- Redact sensitive settings from logs, diagnostics, history, and telemetry.
- Limit composition/configuration payload sizes and plan/commit rates.
- Keep deployment-status polling bounded.
- Test VGate publish → VAPI catalog → Vux composition → Valang → Valled end to end.

## Definition of done for the next vertical slice

1. Publish the CSV extractor and one fact component through Vact/VGate.
2. Vux displays both solely from VAPI's live catalog.
3. A user draws a contract-valid port-to-port connection between them.
4. A user authors a fact definition using that fact component's schema.
5. Save/load preserves drawing, layout, endpoints, and fact configuration.
6. Plan contains no client-invented component identity or version.
7. Commit pins releases authorized by VGate.
8. Unavailable/revoked components visibly block deployment without fallback or
   silent deletion.
