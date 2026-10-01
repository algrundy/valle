# Claude implementation brief: connect Vux to the real builder contract

Historical brief: Vux now lives in the sibling `../vux` repository.

## Objective

Finish the Vux builder against VAPI `ComposerService`, make graph editing truly
port-to-port, and add the first component-driven fact-authoring surface. Do not
redesign Valang, VGate, or Valled here. Record backend gaps in
`docs/vapi-todo.md`; never bypass them with frontend fixtures.

The result must let a person load live pieces, place them, wire exact ports,
configure them, author a fact definition tied to its selected fact component,
and save/reopen/validate/deploy the same composition.

## Read first

- `crates/vapi/proto/valle/v1/composer.proto`
- `crates/core/src/components.rs`
- `crates/vapi/src/catalog.rs`
- `../vux/src/lib/api/composer.ts`
- `../vux/src/lib/builder/model.ts`
- `../vux/src/lib/builder/Canvas.svelte`
- `../vux/src/lib/builder/SymbolNode.svelte`
- `../vux/src/lib/builder/Inspector.svelte`
- `../vux/src/routes/build/[world]/+page.svelte`
- `../vux/src/routes/facts/+page.svelte`
- `docs/vapi-todo.md`

Preserve the black-dominant neon appearance and current glyph vocabulary.

## Guardrails

- No production hardcoded component ids, versions, catalog refs, ports,
  configuration fields, or pools.
- Never edit generated protobuf TypeScript. Run `npm run api:generate`.
- Never generate Valang in Vux; VAPI owns lowering.
- Client validation is feedback, not deployment authority.
- Never silently use `FALLBACK_CATALOG` during a service outage.
- Never use display labels as graph identities.
- Never silently drop unknown saved configuration.
- Never log secrets or sensitive configuration values.

## Step 1 — make catalog loading live and honest

1. Remove production use of `FALLBACK_CATALOG` from
   `../vux/src/lib/api/composer.ts`.
2. Make `loadCatalog` return a discriminated result: ready with entries and
   catalog digest, or unavailable with a safe reason. Do not return fake entries.
3. Keep fixtures only in explicit tests/demo mode. Demo mode must be visibly
   marked and unable to Deploy.
4. Store `catalogDigest` in page state. A changed digest makes the prior plan stale.
5. Remove `SPACE_ID = 'sec-research'`. Derive space from authenticated workspace
   or route data. Add a route segment if necessary; do not replace it with another constant.
6. Show distinct loading, empty, unavailable, and ready states. Existing drafts
   can remain visible in an outage, but adding, planning, and deploying must block.
7. A saved symbol missing from the current catalog is unavailable. Mark it and
   block deployment; `localDiagnostics` currently ignores this case and must not.

## Step 2 — retain the complete server model

1. Map the metadata listed in `docs/vapi-todo.md` when VAPI exposes it: version,
   port descriptions/cardinality, setting defaults/sensitivity/apply mode,
   tags, and runtime/artifact kind.
2. Treat `Port.carries` as the exact contract id. Use label/description for prose.
3. Initialize settings from server defaults. Do not invent zero, false, the
   first choice, or empty values when a declared default exists.
4. Use secret controls for sensitive settings and never echo values in errors.
5. Treat catalog refs as opaque strings: compare them, but never parse/build them.

## Step 3 — implement real port-to-port wiring

The current gesture starts at one generic output handle, lands on an entire
destination ring, and calls `connect(fromId, toId)`. It guesses sole ports,
creates blank endpoints for multi-port pieces, and `linkExists` incorrectly
forbids distinct port links between the same two symbols.

1. Render one handle for every output and input port. Accessible labels must
   name symbol, direction, port label, and contract.
2. Change the drag session to carry pointer id, source symbol id, source port
   name, source contract, and pointer coordinates.
3. Finish only on a specific input handle. The destination ring remains for
   select/move and must never guess a port.
4. Highlight only inputs with exactly matching contracts, no cycle, and free
   cardinality. Dim incompatible inputs without hiding them.
5. Capture the pointer for the gesture. Clean up on pointer-up, pointer-cancel,
   Escape, and component destruction. Support mouse, pen, and touch.
6. Store explicit `fromPort` and `toPort` on every new link.
7. Detect duplicates by the full four-tuple `(from symbol, from port, to symbol,
   to port)`. Permit different port pairs between the same symbols.
8. Enforce `multiple`: a non-multiple input accepts one incoming edge.
9. Draw wires from actual port anchors, not ring centers. Recompute anchors after
   resize/movement without persisting DOM coordinates.
10. Make wires selectable and removable, showing both endpoint port names.
11. Add keyboard linking: focus output, begin, traverse compatible inputs,
    confirm or cancel.

Refactor toward:

```ts
type LinkEndpoint = { symbolId: string; port: string };
type ConnectRequest = { from: LinkEndpoint; to: LinkEndpoint };
```

Do not store coordinates or DOM ids in `BuilderLink`.

## Step 4 — repair Add downstream

1. Start from a specific output. If several exist, ask the user which one.
2. Filter by exact contract id.
3. Auto-connect only when exactly one compatible input exists; otherwise ask.
4. Never create links with blank ports.
5. Add symbol + connection as one undoable edit. On failure, retain neither
   unless the user explicitly chose to place the symbol unconnected.

## Step 5 — repair the configuration inspector

1. Keep it driven by the selected catalog entry's schema.
2. Preserve valid values across catalog refreshes.
3. Anchor server setting diagnostics beside the corresponding control.
4. Empty numeric input is not zero; retain it as missing/invalid.
5. Replace permanent comma-flattening of text lists with a proper list editor.
6. On component replacement, compare schemas, show discarded values, and ask
   before clearing incompatible data.

## Step 6 — add the fact builder

Replace `/facts` placeholder with a component-driven authoring workflow.

1. Start by choosing a live catalog entry whose kind is `fact`.
2. Create/select its fact symbol. The definition belongs to that symbol's exact
   `catalogRef`; this is its binding to the specific fact component.
3. Render fields from that component's configuration schema. Do not assume all
   fact components use `concept` and `identity` or share one global form.
4. Store values in that fact symbol's settings/configuration so existing
   save/load/plan/commit carries them.
5. Show component name and version. If revoked/missing, preserve the draft,
   mark it unavailable, and block deployment.
6. Preview user-facing fact name, accepted/emitted contracts, identity fields,
   and evidence/confidence requirements when declared by the component.
7. Reuse the same port graph primitives so extractor output can wire visually
   into the fact component. Do not create a second graph format.
8. If nested structures cannot fit the current setting contract, implement the
   VAPI contract first. Never hide undocumented JSON in a string.
9. Switching fact components revalidates the whole definition and shows which
   fields survive or are discarded.

First acceptance scenario:

- A fact compiler appears only because VAPI returned it.
- Selecting it creates a fact symbol carrying that catalog ref.
- Required fields render from its metadata.
- A compatible extractor output wires to its input port.
- Save/reload preserves component association, values, endpoints, and layout.
- Planning resolves the version server-side.
- Revoking/removing the component blocks Deploy without deleting the draft.

## Step 7 — save, plan, deploy, and undo

1. Preserve composition, layout, explicit endpoints, settings, and fact values.
2. Every semantic edit invalidates the last plan. Layout edits mark the draft dirty.
3. Deploy plans the exact snapshot and commits only that returned digest.
4. Preserve idempotency keys across uncertain retries. Status checks never resubmit.
5. A changed catalog digest visibly requires re-planning.
6. Render diagnostics at symbol/link/setting anchors.
7. Add an edit-history stack for add/remove/move/connect/disconnect/configure.
   Deployment rollback remains a server operation; UI edit Undo is not rollback.

## Required tests

- Catalog unavailable versus legitimately empty.
- Unknown/revoked saved catalog ref.
- Exact contract matching and incompatible rejection.
- Drag output port to input port with mouse and keyboard.
- Two-output/two-input pieces.
- Two distinct port links between the same symbols.
- Non-multiple input capacity and cycle rejection.
- Pointer cancellation/Escape.
- Removing a node removes incident links; Undo restores both.
- Save/load preserves explicit endpoints and positions.
- Fact definition remains tied to its fact component.
- Changing fact component revalidates values.
- Stale catalog/plan cannot deploy.
- No production path imports fallback catalog.

Run before handoff:

```text
npm run api:generate
npm test
npm run check
npm run build
```

Run focused VAPI composer tests if protobuf/request shapes changed. Return files
changed, fallback behavior removed, link behavior implemented, fact component
used, test results, and any backend blocker—without a frontend bypass.
