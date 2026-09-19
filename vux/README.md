# Vux

valle's evidence-first research interface.

## Investigation preview

The new frontend surfaces use synthetic records and local browser storage. They do
not submit jobs, perform live Tantivy queries, or verify on-chain activity.

- **Sources** (`/upload`): local CSV/TSV/JSON inspection, editable field names and
  types, identity selection, and a built-in synthetic launch sample. Files are
  limited to 2 MB; saved profiles retain at most 100 preview rows.
- **Fact map** (`/facts`): spatial field binding and assertion preview. Uses the
  saved source profile, with a synthetic default when no profile is saved.
- **Pipeline** (`/build`): inspectable five-stage demo, editable local settings,
  progress playback, cancellation, and an optional simulated failure. Playback
  does not execute the underlying transformations.
- **Explore** (`/search`): plain search and a limited Tantivy-style syntax preview;
  map/table views, selection, pan/zoom, keyboard navigation, relationship paging,
  branch collapse, back-navigation, saved views, and source-row provenance.
  Results are a separate synthetic fixture, not computed from uploaded files.

Relationship pages are generated asynchronously only when requested, three at a
time. The map has a 60-node working limit and culls off-screen node elements.
`neighbors()` in `src/lib/investigation/model.ts` is the future API boundary.
The query preview supports words, quoted phrases, `kind:`, `label:`, AND, OR,
and NOT; unsupported syntax shows an error instead of pretending to run Tantivy.

Suggested walkthrough: Sources → Try launch sample → Save field profile → Map
these fields → Save map → Open pipeline → Run sample preview → Explore results.
Select a node, load relationships, inspect provenance, and save/restore a view.

The original full composer remains at `/build/[space]/[world]`, and the advanced
fact blueprint study remains at `/facts/[space]`. Worlds and Runs retain their
existing API integrations. The root route still opens Worlds.

## Development

Install dependencies and start the interface:

```sh
npm install
npm run dev
```

## vapi connection

Vux calls `vapi` with generated Protobuf types over gRPC-Web. Start `vapi` on
its default `127.0.0.1:50051` address before starting Vux. The original composer shows its catalog connection state. The investigation
preview is explicitly local and does not require VAPI.

To use a different address, create `.env.local`:

```text
PUBLIC_VAPI_URL=http://127.0.0.1:50051
```

Regenerate the TypeScript contracts whenever `vapi.proto` changes:

```sh
npm run api:generate
```

The generator detects either `../crates/vapi/proto` or `../vapi/proto`.
Fedora needs both `protobuf-compiler` and `protobuf-devel` installed.

## Verification

```sh
npm test
npm run check
npm run build
```
