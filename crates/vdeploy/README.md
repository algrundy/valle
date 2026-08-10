# vdeploy

`vdeploy` is the thin deployment compiler for Virgil. It validates the typed
`core::DeploymentPlan`, canonicalizes its JSON, publishes that exact blob under
its BLAKE3 digest, and renders the configuration needed to start `vworker`.
It is not a scheduler and does not stay in the job execution path.

## First Vact-shaped proof

The included plan deliberately matches the existing Vact demo release:
`virgil.csv-to-json@0.1.0`, input `document.csv`, output
`records.csv.json`, and ABI `virgil:vact@1.0.0` at descriptor resolution time.

```sh
cargo run -- vact-plan > /tmp/csv-plan.json
cargo run -- validate < /tmp/csv-plan.json

export MINIO_ENDPOINT=http://127.0.0.1:9000
export MINIO_ACCESS_KEY=minioadmin
export MINIO_SECRET_KEY=minioadmin
cargo run -- publish --allow-http < /tmp/csv-plan.json
cargo run -- compose < /tmp/csv-plan.json > /tmp/compose.yaml
```

The generated stack defaults to `vworker check`. That is intentional: the
current worker can retrieve and validate the exact MinIO plan, but its concrete
NATS, MinIO artifact, audit, and Wasmtime adapter assembly is not installed in
`vworker run` yet. Pass `compose --worker-mode run` only after that seam lands.

Vact remains a separate repository. Build and publish its component with
`vactl`; `vdeploy` publishes deployment plans, not component releases.

## Next seam

After the bootstrap proof, add JetStream reconciliation from the plan's exact
input, output, and audit subjects. The worker runtime adapters and a small dev
job submitter are then the remaining pieces for CSV input to typed output.
