# Local Sact deployment slice

This is an explicit Linux development path for one Sact service process. It
proves that a locally built artifact can become a running deployment, be
observed and stopped, and be deployed again through the same Valled CLI.
It requires no Kubernetes, PostgreSQL, NATS, MinIO, or container runtime.

## Verified code state before this change

| Area | Existing implementation | Missing local connection |
| --- | --- | --- |
| Sact | Native service binaries with `check-config`/`serve`, shared lifecycle, configuration loading, health and graceful drain. No general `sact` deployment CLI. | A trivial resource-free acceptance service and a content-pinned native binary artifact. |
| Valled | Valang compilation, service-lane planning, immutable production plan publication, candidate promotion, undeploy and reconciliation. Current live actuator is k3s. | A host-process development entry point using the existing compiler and planner. |
| Vworker | Native-service HTTP identity handshake, invocation, health probes and resource preparation. k3s starts the service container. | Ownership of a native child process outside a pod. |
| Manifest/artifact | Production `Deployer::deploy` calls `planner::compile`, resolves `NativeServiceDescriptor` entries, seals required resources and publishes plans. A native descriptor requires a digest-pinned OCI image; a binary on disk alone cannot satisfy that path. | An explicit local artifact type, without pretending a binary digest is an OCI image digest. |

Relevant code is `crates/valled/src/deploy/{actuate.rs,planner/mod.rs}`, the
k3s runtime in `crates/valled/src/deploy/runtime/`, and Vworker's
`adapters/native_service.rs`, `runtime_assembly.rs`, and `health.rs`.
The older `deployment-lifecycle.md` describes a removed Docker actuator;
current runtime source is authoritative.

## Run

Keep Valle, Sact and Vact in sibling directories (the existing workspace path
dependencies require this layout). Build from the respective roots:

```sh
# Valle
cargo build --locked -p valled -p vworker
# Sact
cargo build --locked -p sact-hello
```

From the Sact root:

```sh
# Choose a free port. The artifact records the exact built binary's BLAKE3 digest.
target/debug/sact-hello artifact --port 18080 > /tmp/hello-artifact.json

../valle/target/debug/valled local deploy \
  --file examples/local-hello.val \
  --artifact /tmp/hello-artifact.json \
  --worker ../valle/target/debug/vworker \
  --state-dir /tmp/valle-hello

curl --fail http://127.0.0.1:18080/
../valle/target/debug/valled local status --state-dir /tmp/valle-hello
../valle/target/debug/valled local stop --state-dir /tmp/valle-hello
```

Repeat the same `local deploy` command after stopping. Each successful deploy
gets a new deployment UUID and private revision directory. Deploying while the
previous supervisor is live is refused; `stop` is idempotent after clean
shutdown. Regenerate the artifact document after rebuilding the service.

For a repeatable acceptance check with a randomly chosen local port:

```sh
python3 scripts/local-deployment-smoke.py \
  --valled ../valle/target/debug/valled \
  --vworker ../valle/target/debug/vworker \
  --hello target/debug/sact-hello \
  --report /tmp/local-deployment-acceptance.json
```

The check verifies actual HTTP responses, revision identity, graceful stop,
closed listener, redeployment, executable integrity rejection, duplicate-deploy
rejection, child-crash reporting, occupied-port rejection and recovery from a
failed startup. It stops all service processes it starts.

## Lifecycle and artifact handling

1. Sact's `artifact` command hashes the actual executable and declares its id,
   version, arguments, health interface and contracts in `LocalServiceArtifact`.
2. `valled local deploy` verifies the bytes, compiles Valang with the normal
   compiler and planner, and checks service identity, contracts and the fixed
   replica policy of one. Multi-world, multiple-runner and routed plans fail.
3. Valled writes a private revision containing the compiled manifest, deployment
   plan, generated Sact configuration, executable snapshot and launch document.
   The configuration generator is shared with production planning. Artifacts
   and configuration are fixed for that revision; there is no hot reload.
4. Valled launches `vworker supervise-native`. The worker verifies the snapshot
   digest again, refuses an occupied port, launches the service with standard
   `--config`/`--resources` arguments, and probes real readiness and liveness.
   Sact health replies include both service and deployment identities.
5. A private Unix socket handles status and stop requests. Control never kills
   a process using a PID read from an old state file. Mutating CLI commands are
   serialized with a file lock.
6. Stop sends SIGTERM to the owned child, waits up to 32 seconds for the Sact
   runtime's 30-second drain, and kills/reaps it if necessary. A forced shutdown
   is recorded as failed. The final outcome is persisted after reaping. Child
   death or failed liveness is reported as failed, never stale healthy state.

An interrupted CLI startup kills its supervisor; on Linux a parent-death
signal also kills the owned service if the supervisor is killed abruptly.
Abrupt supervisor death can leave an unfinished local state directory with no
terminal outcome. Status fails explicitly in this case; it never guesses
success or signals a persisted PID. Inspect the revision's `supervisor.log`
and use a fresh state directory after checking that the old service is gone.

## Scope of the evidence

This is a process lifecycle gate. The existing production daemon remains k3s
based. This local command does not submit to the PostgreSQL inbox, activate
production revisions, dispatch NATS jobs, validate configuration against a
remote schema object, register releases, seal credentials, isolate native code,
or reconcile/scale processes automatically. The launch document references the
local artifact; the saved production-shaped deployment plan is planning evidence,
not an activated production plan.

`sact-hello` is deliberately credential-free and loopback-only. Its greeting
and no-op reference-consumption endpoint are development fixtures. Concurrency
and request/drain deadlines use the shared Sact runtime; host memory/CPU quotas
and descendants of arbitrary process trees are outside this single-process
slice. The proof makes no claim about those production controls or durable
job execution. The next deployment gate is the existing k3s lifecycle with a
real OCI descriptor and infrastructure; the next execution gate is a bounded
Vworker invocation and terminal receipt.
