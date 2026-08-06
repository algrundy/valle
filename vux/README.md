# Vux

Virgil's evidence-first research interface.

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
