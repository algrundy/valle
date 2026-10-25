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
- Composition drafts are immutable revisions in Valled's PostgreSQL when
  `VAPI_DATABASE_URL` is set (memory only otherwise). Deploy names a saved revision.

## P0 — finish the Vux catalog contract

- [x] `CatalogEntry.version`/`tags` now project the release's signed version
  and tags (`crates/vapi/src/catalog.rs::to_proto`).
- [x] `Port.multiple`/`description` and `SettingField.default_value`/
  `sensitive`/`apply_mode` are now on the wire and projected from the
  already-existing `ComponentPort`/`ConfigurationField` core types.
- [x] `Port.carries` is documented and used as an exact contract identity;
  `label`/`description` carry the human text.
- [x] `crates/vapi/src/catalog.rs::tests` cover version/tags/multiple/
  default-value/sensitive projection from a release.
- Still open: artifact/runtime kind (`wasm_component` or `oci_service`) once
  Sact exists; registry update time once VGate exposes it; a raw component
  id separate from the opaque `ref` (not yet shown to need one — `ref` plus
  `version` covers what Vux currently displays).
- Regenerate Vux protobuf TypeScript after protobuf changes; never edit it manually.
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

- [x] Edge identity is `(from_symbol, from_port, to_symbol, to_port)`
  (`validate_composition`'s `connections` set).
- [x] Multiple edges between the same symbols are permitted when port pairs
  differ (`two_distinct_port_pairs_between_the_same_symbols_are_both_accepted`).
- [x] Port names are required when an endpoint has multiple choices; omitted
  sole ports stay backwards-compatible (`resolve_port`).
- [x] Exact output/input contract equality (`incompatible_connection`).
- [x] Input cardinality: a non-`multiple` input rejects a second incoming
  edge (`input_overconnected`).
- [x] Duplicate ports (`unknown_setting`/catalog validation on publish),
  dangling endpoints, self-links, cycles (`cyclic_connection`, Kahn's
  algorithm over accepted edges), unavailable releases
  (`catalog_item_unavailable`), unknown configuration (`unknown_setting`),
  and configuration types (`validate_setting_value`) are all validated.
- [x] Table-driven tests in
  `crates/vapi/src/services/compose/validation/composition.rs::tests` cover
  multi-port nodes, distinct same-node edges, mismatches, exhausted inputs,
  cycles, and omitted sole ports.
- Still open: mirroring every one of these checks client-side in Vux for
  immediate feedback (VAPI stays authoritative either way).

## P1 — durable composition storage

- [x] Drafts persist in Valled's PostgreSQL (`compositions`,
  `composition_revisions`, migration 0020); every save is an immutable
  revision, layout is stored beside but outside the content digest.
- [x] `base_revision` optimistic concurrency is enforced in the database.
- [x] Deploy names a saved revision; Vapi deploys its stored snapshot and
  records space/composition/revision/digests in `composition_submissions`.
- [x] Editing a draft never changes what a submitted revision deploys.
- Still open: principals. `space_id` is client-supplied; `owner_id` and
  `saved_by` columns exist but nothing sets or enforces them.
- Scope all reads/writes by principal and space.
- Add list, rename and archive. (Per-revision history is readable through
  `LoadComposition.revision`; the catalog digest of each deployment is in
  `composition_submissions`.)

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
- No `ComponentPort`/`ConfigurationField` metadata currently marks a field as
  "identity" or "evidence/confidence requirement" — Vux's fact builder can
  only render a schema-driven form of whatever fields a release declares. If
  a distinct identity/evidence preview is wanted, add real schema markers
  here first; don't let Vux invent a naming convention (`concept`/`identity`)
  client-side.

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
