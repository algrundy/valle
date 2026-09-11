# Local Valled-to-vworker demo

This exercises the actual control path: Valled accepts Valang, publishes a
runner plan, creates NATS topology, starts a Docker worker, schedules one job,
and verifies its MinIO result. It uses insecure local credentials and ingress;
do not use these settings outside a development machine.

Use the [deployment runbook](../../../docs/deployment-runbook.md) for the
current staged-activation procedure, preflight checks, and troubleshooting.
In particular, correct and verify the deployment-scoped JetStream wildcards
described there before running this example.

Prepare infrastructure, signed component artifacts, the CSV input, and the
two local binaries:

```bash
cd /home/smackman/flatfoot-intelligence/valle
docker compose up -d postgres nats minio
./scripts/local-vworker-demo.sh setup
cargo build --locked -p valled
target/debug/valled release register \
  --file .local-demo/release.json \
  --activate
```

In the first terminal, run Valled on the host so it can control local Docker:

```bash
cd /home/smackman/flatfoot-intelligence/valle
. .local-demo/signing.env
export DATABASE_URL=postgres://valle:valle@127.0.0.1:5432/valle
export NATS_URL=nats://127.0.0.1:4222
export MINIO_ENDPOINT=http://127.0.0.1:9000
export MINIO_REGION=us-east-1
export MINIO_ACCESS_KEY=minioadmin
export MINIO_SECRET_KEY=minioadmin
export MINIO_ALLOW_HTTP=true
export VALLE_WORKER_IMAGE=valle/vworker:dev
export VALLE_RUNTIME=docker
export VALLE_DOCKER_NETWORK=valle_default
export VALLE_CONTAINER_NATS_URL=nats://nats:4222
export VALLE_CONTAINER_MINIO_ENDPOINT=http://minio:9000
export VALLED_INGRESS_MODE=insecure-development-open-tcp
export VWORKER_DESCRIPTOR_KEYS_JSON="{\"development\":\"$VWORKER_DESCRIPTOR_PUBLIC_KEY\"}"
export VWORKER_MINIO_READ_ROUTES=primary:valle-plans,primary:valle-components,primary:valle-evidence
export VALLED_ACTIVATION_TIMEOUT_SECONDS=120
target/debug/valled run
```

In a second terminal, deploy the world and run the job-specific acceptance
check:

```bash
cd /home/smackman/flatfoot-intelligence/valle
export DATABASE_URL=postgres://valle:valle@127.0.0.1:5432/valle
export NATS_URL=nats://127.0.0.1:4222
export MINIO_ENDPOINT=http://127.0.0.1:9000
export MINIO_REGION=us-east-1
export MINIO_ACCESS_KEY=minioadmin
export MINIO_SECRET_KEY=minioadmin
export MINIO_ALLOW_HTTP=true

target/debug/valled submit \
  --file crates/valled/examples/local-csv.val \
  --idempotency-key "local-csv-$(date +%s)" \
  --wait-seconds 60

target/debug/valled acceptance \
  --work-file crates/valled/examples/local-csv-work.json \
  --timeout-seconds 60
```

A passing acceptance report verifies the exact job, execution and trace IDs;
healthy deployment state; output contract and record count; 145-byte object;
Blake3 digest; exact Apple and Microsoft records; and absence of a matching
dead letter.

Before stopping Valled, remove the demo through the control plane so its
containers, consumers, active plans, and PostgreSQL state agree:

```bash
target/debug/valled undeploy --world-id valled-demo
```

Then stop Valled with `Ctrl-C`.
