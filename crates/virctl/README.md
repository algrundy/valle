# virctl

`virctl` is the single human and automation-facing CLI for Virgil. Individual
services remain libraries or daemons; users should not accumulate separate
`vactl`, `vdeploy`, and `virgild` command grammars.

```text
virctl
├── component publish
├── release register | activate
├── deployment validate | apply | compose
├── job submit | inspect
└── sandbox up | down | status
```

JSON-bearing commands read one document from standard input by default. `--file`
exists for scripts, but configuration is not modeled as a mounted file.

The first scaffold uses `EmitBackend`: it parses every command into a typed,
serializable `Operation` and prints it. This lets us stabilize the operator API
without embedding service logic or shelling out to legacy CLIs. Replace it with
a composite backend whose adapters call:

- the Vact publishing library for `component`;
- the virgild client/API for `release` and `job`;
- the vdeploy library for `deployment`;
- the local Compose API for `sandbox`.

The CLI must remain a coordinator. Domain validation, immutable publication,
release resolution, outbox transactions, and worker execution stay in their
own crates.
