# Deployed k3s pipeline (development)

Valled, Vroster, Vworker and the native services now run in the existing
`valle-dev` namespace. A terminal, host Valled/Vroster process or host
PostgreSQL/NATS/MinIO port-forward is not required to keep the pipeline running.
This is a single-node development deployment with explicit unauthenticated
NATS/HTTP opt-ins. It is not an Internet-facing or highly available installation.

```text
operator -> in-cluster Valled submission inbox -> compile/activate worker pods
operator -> in-cluster Valled schedule -> PostgreSQL dispatch outbox
  -> JetStream runs -> Vworker + Vextract -> stored document-text-v1
  -> JetStream commands -> Vroster receipt/catalog + PostgreSQL workflow outbox
  -> JetStream runs -> Vworker + Vprose -> stored prose-observations-v1
  -> JetStream commands -> Vroster terminal receipt/catalog
```

Queue messages carry typed object references; PDF/text/observation bytes stay
in object storage. Vroster loads the exact workflow plan exported from the
active deployment. It runs one pinned workflow per deployment, including both
source and terminal result consumers. This deployment does not discover new
worlds automatically: rerun `deploy` after promoting a replacement revision.

## Use the existing development stack

Prerequisites: the infrastructure, Vworker image, runtime Secrets and
C.H. Robinson assets previously provisioned by the development scripts. The
native image digests, schemas and resource document must exist under
`.local-k3s/ch-robinson/`; `infra.env` and `service-recipient.txt` must exist
under `.local-k3s/`. Keep this directory private; it contains credentials.
The proof also reuses the existing saved complaint ObjectRef from the October 9
run, checking the object against its SHA-256 before scheduling fresh work.
It does not import into Vux or overwrite the original evidence.

From the Valle root:

```sh
scripts/k3s-control-dev.sh images
scripts/k3s-control-dev.sh deploy
scripts/k3s-control-dev.sh prove --restart-router
scripts/k3s-control-dev.sh status
```

`images` builds the current locked Cargo sources, strips the host Linux
binaries and packages them with the installed Kubernetes and NATS clients.
The runtime image validates binary compatibility while building. This is a
local development packaging path, not a cross-platform release build. It uses
the cached `debian:trixie-slim` base without build-network access and publishes
to the existing localhost development registry. Images are deployed by digest.
The registry and existing worker image distribution remain development tooling;
use a durable authenticated registry and pinned worker image for a real release.

`deploy` applies namespaced RBAC, configuration and Secrets, starts Valled,
submits the example source with its stable idempotency key, exports the active
workflow plan, and starts Vroster. An init container applies Vroster migrations
in its separate database. Configuration hashes trigger restarts when a plan,
environment or resource changes. Operations are serialized by a local lock.
The script refuses to run alongside the old host controller units; stop those
before switching. It leaves backing services, active worker pods and evidence
intact. Existing host port-forwards can remain stopped.

The controller service account can manage only namespaced Deployments and
ConfigMaps and observe pods. Vroster mounts no Kubernetes API token. Both run
as non-root users with read-only root filesystems. Bootstrap ownership labels
are distinct from Valled worker ownership so the orphan sweeper cannot delete
its own controller or the router. Resource plaintext mounts only into Valled;
the worker runtime private identity is not mounted into it. Generated manifests
containing Secrets are mode 0600, never checked in or printed by the tooling.

Valled's startup/readiness marker confirms initialization completed; its main
control-plane task and dispatch relay are monitored so unexpected termination
fails the process. This is not a full dependency or progress health check.
Vroster readiness checks PostgreSQL and live pull requests on every pinned
result consumer. Unexpected result-consumer termination fails its workflow
engine instead of leaving a process that silently stops routing.

## What the proof checks

The proof records a new execution/trace and submits only Vextract. Vroster
must automatically dispatch Vprose. It downloads both committed outputs inside
the controller pod and checks their recorded digests and sizes, all 66 source
pages and the two expected USDOT observations. Source and output references,
queue evidence, scheduling reports and counts are saved under
`.local-k3s/control/proofs/<execution>/`; only references and reports persist,
not another local copy of the evidence bytes.

With `--restart-router`, Vroster is scaled to zero before scheduling. Vextract's
result must be present durably in JetStream while Vroster has recorded nothing.
The proof then restores Vroster and waits for both stages to complete. A finally
handler restores it if the check fails. This tests a router outage, not a broker,
database, worker or whole-node failure. Run this option only when interrupting
this development workflow is acceptable.

The initial work is resubmitted with the same idempotency key; its job id must
stay unchanged. The extraction result is also published again without a broker
deduplication header. The proof waits for the result consumer's acknowledgment
before checking there are exactly two receipts, one downstream dispatch, two
catalog outputs and no unpublished workflow dispatches. Database receipt and
outbox constraints provide idempotency under at-least-once delivery; this is
not a claim of exactly-once execution of arbitrary external side effects.

Historical failed candidate revisions now retain their failed status while
cleanup can retry. Completed cleanup records are excluded from convergence;
they no longer prevent healthy active worlds from being reconciled.

## Scope of the first deployed slice

This live proof covers **service -> service**. The route envelope already has
component-descriptor and native-service targets, but component -> component,
component -> service and service -> component still need deployed acceptance
fixtures. Treat those as the next transport tests before adding agent messages
or another component framework. RF multi-input joins and a deployed Valagent
executor are separate work and are not supplied by this pipeline deployment.

## Recorded verification

Verified on October 14, 2026 (America/Chicago; timestamps below are UTC):

- Control image: `localhost:5000/valle/control@sha256:1a428d9228d700f77192ba4eeef83ee119d23bdbbe245074716cd9b25d100858`.
- Deployment: `01a122c0-6f8b-79f2-9d15-d72f917c6c50`.
- Execution/trace: `k3s-proof-20261015T004144Z-9bad2a0b`.
- Initial job: `01a13d02-0aaf-7850-ac8b-43e6b49a1edf`.
- Router stopped before extraction, durable result observed, router restored,
  both output objects verified, duplicate result acknowledgment observed.
- Final per-execution counts: 2 receipts, 1 downstream dispatch, 2 catalog
  outputs, 0 unpublished workflow dispatches.
- Valled/Vroster unit tests and the 16-test reconciliation/lifecycle suite
  (including database tests in a separate temporary database) passed.
  Clippy completed with existing repository warnings.

Detailed reports are in `.local-k3s/control/proofs/k3s-proof-20261015T004144Z-9bad2a0b/`.
The temporary database and admin port-forward were removed after testing.
