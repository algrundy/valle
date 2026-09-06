# Vux

valle's evidence-first research interface.

## Pages

- **Worlds** (`/`, `/worlds`) — every ECS world `vapi` can compile, with live validity and size.
- **Build** (`/build/[world]`) — the visual system/world builder. Every node, edge, and count
  on the canvas comes from `vapi` actually compiling that world's Valang source
  (`BuildService`) — nothing here is hand-authored graph data.
- **Facts** (`/facts`) — a placeholder for the fact plane (assert/supersede/retract); there's no
  dedicated browsing API yet, so facts currently surface through query results in Search.
- **Search** (`/search`) — the evidence-first tram workbench: network/document/XY/table result
  views over `QueryService`.
- **Runs** (`/runs`) — watches one execution's event stream (`ExecutionService`).

## Development

Install dependencies and start the interface:

```sh
npm install
npm run dev
```

## vapi connection

Vux calls `vapi` with generated Protobuf types over gRPC-Web. Start `vapi` on
its default `127.0.0.1:50051` address before starting Vux. The header shows
`vapi live` when the connection succeeds and `local fixtures` when it falls
back to embedded development data.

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
npm run check
npm run build
```
