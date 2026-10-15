# First local k3s deployment

> To keep Valled and Vroster running in the cluster, follow [Deployed k3s pipeline](k3s-pipeline.md). The host-controller steps below are the earlier development smoke test.

This is the smallest live Valled smoke test: deploy the existing CSV WASM
component into one Vworker pod. It proves image placement, release resolution,
object-store access, NATS topology, health, and Valled's recorded deployment
state. It does **not** test document upload, Vreader/Vwriter, PDF extraction, or
fact results.

Run commands from the Valle repository root. The script uses an isolated
`valle-dev` namespace and a gitignored `.local-k3s` directory. PostgreSQL,
NATS, and MinIO each get a local-path persistent volume, so restarting a pod
does not discard their data. The script never deletes the namespace or volumes.

```sh
./scripts/k3s-dev.sh up
./scripts/k3s-dev.sh component
./scripts/k3s-dev.sh image
./scripts/k3s-dev.sh import-image
```

`up` creates the backing services and four buckets. It also starts persistent
user-systemd port-forwards on host loopback ports 5432, 4222, and 9000. Valled
and Vactl use those addresses; pods use `postgres`, `nats`, and `minio` inside
the namespace. The script does not reuse the unrelated `vcapture` containers.

`component` builds Vact's `virgil.csv-to-json`, publishes it to the new MinIO,
registers/activates its signed release in Valled's PostgreSQL, and installs the
worker verification and object-store Secrets. It creates a development signing
key once under `.local-k3s` and never prints the private key.

`image` builds the Vworker OCI image with Podman and saves
`.local-k3s/vworker.oci`. The separate `import-image` step copies it into k3s's
containerd image store. This may prompt for sudo in your normal terminal:
Podman's images and k3s's images live in different stores. Rebuild and reimport
after changing Vworker's code.

Start Valled in one terminal and leave it running:

```sh
./scripts/k3s-dev.sh run
```

In a second terminal, submit the example system and inspect it:

```sh
./scripts/k3s-dev.sh deploy
./scripts/k3s-dev.sh status
kubectl -n valle-dev get deployments,pods -l app.kubernetes.io/managed-by=valled
```

Pass means the submission is `compiled` and the Vworker pod is ready. The
`deploy` command records its submission ID and shows that same submission on
reruns; it will not silently create duplicate revisions. If it fails, inspect
`kubectl -n valle-dev describe pod <pod>` and the saved submission status before
trying a new revision. `scripts/k3s-dev.sh status` is safe to rerun.

The next gate is one scheduled CSV object and a traceable result or error. That
needs an immutable `TypedObjectRef` uploaded to `valle-evidence`; the example
shape is `crates/valled/examples/local-csv-work.json`. Deploying a healthy pod
does not imply that a document has been processed.

`./scripts/k3s-dev.sh stop-forwards` stops only the three host connections.
The cluster's services and data remain available to pods. Run `up` again to
restore host access. This stack uses local development credentials and Valled's
explicit `insecure-development-open-tcp` ingress mode; it is for this PC only.
