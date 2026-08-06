# vapi

`vapi` is both the reusable Rust API library and the Virgil server executable.
It owns transport contracts and application boundaries; storage engines remain
behind adapters so Vux never needs to know whether a result came from Postgres,
ClickHouse, Tantivy, MinIO, or a Virlang execution.

## Run

Install Protobuf on Fedora if it is not already present:

```sh
sudo dnf install protobuf-compiler
```

Then run the server:

```sh
cargo run
```

It listens on `127.0.0.1:50051` by default. Override that with
`VAPI_ADDRESS`. Native gRPC and browser-compatible gRPC-Web share the port.

The initial implementation deliberately uses fixture views and in-memory upload
sessions. It proves the contract without prematurely binding the API to storage.
The upload endpoint does not accept document bytes through gRPC: the production
adapter will return presigned multipart MinIO targets and place completed objects
into quarantine before ingestion.

## Boundaries

- `QueryService`: typed intent in, one of four view envelopes out.
- `EntityService`: entity search and evidence-backed neighborhoods.
- `DocumentService`: document presentation with exact evidence anchors.
- `UploadService`: multipart session lifecycle, never caller-selected object keys.
- `ExecutionService`: server-streamed acquisition/extraction progress.

User and workspace identity are intentionally absent from request bodies. An
authentication interceptor will derive both from verified credentials and attach
them to the server request context.

