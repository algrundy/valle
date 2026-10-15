# C.H. Robinson complaint — live development run

> The host-controller setup below documents the October 9 run. The current [deployed k3s pipeline](../../../../docs/k3s-pipeline.md) runs Valled and Vroster in the cluster and includes an offline-router recovery proof.

One repeatable run of the original complaint (*Stevens Trucking Co. et al. v.
C.H. Robinson et al.*, E.D. Tex. 2:26-cv-00869, SHA-256
`bafa91f91c16614dbf22f431f4e7c7617b334ac9205db7bfec526fda3e035f4e`) through
deployed services on the local k3s development stack:

```text
Vux-stored original PDF ──(development ingress: verify SHA-256, upload, read back)──▶ MinIO
  valled schedule ─▶ Vworker + Vextract  ──▶ document-text-v1 (66 pages, NFC, code-point page map)
  Vroster: receipt + catalog + outbox relay (route text-to-prose)
                  ─▶ Vworker + Vprose    ──▶ prose-observations-v1 (mentions, context spans)
  Vroster: terminal receipt + catalog ─▶ verified export ─▶ Vux (read-only, re-verified)
```

**Development only.** Ingress is an operator script, not VAPI's upload API and
not Vwriter. Mentions are observations, not facts, claims, or entity matches.

## Files

| File | What it is |
| --- | --- |
| `ch-robinson.val` | The world: `lane: service` systems `vextract` and `vprose`, one explicit `document-text-v1` route, the pattern set pinned by BLAKE3 digest as a Vprose binding input. No credentials or endpoints. |
| `prose-patterns-v1.json` | The pinned pattern set (investigation data). `setup` refuses to continue if its digest differs from the one in the world. |
| `../../../../scripts/ch-robinson-dev.sh` | Setup, run, status, down. |

## Commands

From the Valle root, with the k3s dev stack's prerequisites (`kubectl`,
`podman`, `jq`, `cargo`, Poppler is *not* needed on the host):

```sh
scripts/ch-robinson-dev.sh setup    # images → registry, assets, sealing, Valled, deploy, Vroster
scripts/ch-robinson-dev.sh run      # ingress → schedule → wait → verify → import into Vux
scripts/ch-robinson-dev.sh status   # pods, Vroster counts, every recorded run's IDs
scripts/ch-robinson-dev.sh down     # stop the Valled/Vroster user units; keep data
```

Then open Vux and the complaint's document tab: **VALLE RUN · OBSERVATIONS**
lists the mentions. Choose `USDOT 4005857` and press **Open PDF page 49**.

`setup` does, in order:

1. Builds `valled`/`vroster`; builds the Vextract image (binary + Poppler) and
   the Vprose image (spaCy `en_core_web_sm` 3.8.0); pushes both to a local
   registry on `localhost:5000` (podman container `valle-dev-registry`). k3s
   pulls `localhost:5000/...@sha256:<digest>` over HTTP, so no `sudo ctr import`.
2. Uploads the pattern set and both configuration schemas
   (`sact/schemas/*.config.schema.json`) with `valled dev-ingress upload`.
3. Installs the runtime Secrets via `k3s-dev.sh runtime-secrets` (worker token,
   descriptor keys, and the age **service identity**, created once with
   `valled service-key generate`). Writes the 0600 development resource
   document that Valled seals per service (`VALLED_SERVICE_RESOURCES_FILE`).
4. Writes the digest-pinned `NativeServiceDescriptor`s
   (`VALLED_NATIVE_SERVICE_DESCRIPTORS_JSON`) and starts Valled as the user unit
   `valle-dev-valled` with a 0600 `EnvironmentFile`.
5. Submits the world and waits for two Ready pods (Vworker + service each).
6. Checks each rendered `service.json` against the schema its descriptor pins
   (schema bytes fetched by digest).
7. Exports the **active deployment's pinned workflow plan** with the read-only
   `valled workflow-plan --world-id ch-robinson-complaint` and starts
   `vroster serve-workflow --plan` on it (user unit
   `valle-dev-vroster-ch-robinson`, its own `vroster` database).

`run [KEY]` reads the Vux-stored original, checks its SHA-256, uploads it with
`valled dev-ingress upload` (create-only, content-addressed key, read back and
re-hashed), schedules `vextract` with the default idempotency key
`ch-robinson-complaint-<sha256>-v1`, waits for Vroster to catalog both outputs,
fetches and verifies both objects by digest, checks 66 pages and the two ¶258
USDOT mentions, writes `.local-k3s/ch-robinson/runs/<execution>/run.json`, and
imports it into Vux (which re-verifies the observation bytes). It prints:

```text
deployment:     01a122c0-6f8b-79f2-9d15-d72f917c6c50
execution:      chr-exec-20261009T222033Z
trace:          chr-trace-20261009T222033Z
initial job:    01a122c0-f459-79c3-ab0f-49783d481513
text output:    blake3:57969eaf…ead062  job 01a122c0-f459-79c3-ab0f-49783d481513
prose output:   sha256:f3d1129c…1fb603  job route-8b07b84f…37ba47
```

Repeating `run` with the same key returns the original dispatch (Valled now
records an idempotency row for every scheduled job), so there is no second job,
receipt, catalog row, or output object. If a stage does not complete within
`CH_ROBINSON_RUN_TIMEOUT_SECONDS` (default 300), `run` names the stage it
stopped at and saves pod logs, unit journals, and Vroster status under
`runs/<execution>/diagnostics/`.

## What is not covered

- Vworker dead-letters a failed job (for example Vextract's `ocr_required` on a
  page with no text layer), but Valle's `jobs.status` stays `queued`; `run`
  detects failure only by timeout and points at the saved logs.
- Vroster runs on the host, not in the cluster; its plan file must be
  re-exported after a new deployment of the world.
- `kubectl port-forward` is the host's path to MinIO/NATS/PostgreSQL; the forward
  units now restart themselves, but this remains a development transport.
