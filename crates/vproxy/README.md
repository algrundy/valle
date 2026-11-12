# vproxy

Policy-bound HTTPS egress built on [Pingora](https://github.com/cloudflare/pingora)
(pinned `=0.9.0`, OpenSSL backend). It **executes** admitted page fetches and
stages their responses as evidence. It doesn't schedule anything, and it is
not an open forward proxy.

```text
producer (Deno container / Vroster adapter / approved service)
   │  PageFetchSubmission + HMAC                                  (vcapture contracts)
   ▼
vdupe ── claim + outbox (PostgreSQL) ── PageWork ──▶ vproxy
                                                     │ Pingora egress (private UDS)
                                                     │   → TLS-verified origin
                                                     │ stream body → staged object
                                                     │ create-once manifest
                                                     ├── CaptureRef ──▶ vnet ── WARC → Parquet → index
vdupe ◀── FetchFailure (terminal) ───────────────────┘                  │
vdupe ◀── CaptureReceipt (only after WARC/Parquet/index commit) ────────┘
```

Contracts: [`crates/vcapture/README.md`](../vcapture/README.md). Admission:
[`crates/vdupe/README.md`](../vdupe/README.md#page-fetches). Evidence
commit: [`crates/vnet/README.md`](../vnet/README.md).

## Inside the process

One Pingora `Server` runs three services, plus the optional runner listener
([below](#https-boundary-and-the-runner-listener)):

1. **Egress proxy** (`src/egress.rs`, a `ProxyHttp` implementation). It
   listens **only** on a Unix socket created with mode 0600. The phases
   follow Pingora's request lifecycle:
   - `request_filter` accepts a request only if it carries a live
     **single-use ticket** that the in-process worker issued for a fully
     validated `HopPlan`. With no ticket, or a forged or reused one, the
     answer is 403 before any upstream is chosen. Pingora itself answers
     `CONNECT` with 405.
   - `upstream_peer` builds an `HttpPeer` for the **pre-resolved, pinned IP**.
     SNI is always the configured host name (an empty SNI would silently
     disable verification in Pingora's OpenSSL connector), with
     `verify_cert` and `verify_hostname` on. It also sets the connect, TLS and
     read timeouts and ALPN `h1`.
   - `upstream_request_filter` **rebuilds** the request from the plan (method,
     path, `Host`, profile headers, credential), so no downstream header ever
     leaves, including the ticket and any internal routing header.
   - `upstream_response_filter` records the status and headers for the
     worker and rejects a declared `Content-Length` over the policy limit.
     `upstream_response_body_filter` enforces the same byte ceiling while
     streaming. `fail_to_proxy` classifies connect, TLS, certificate and
     timeout failures.
   - Connection reuse is Pingora's upstream pool (`upstream_keepalive_pool_size`).
     Its pool key includes the pinned IP and SNI, so a pooled connection can
     never reach an unvalidated address.
2. **Capture worker** (`src/worker.rs`, a Pingora `BackgroundService`). It is
   a durable JetStream pull consumer on vdupe's work subject. For each job it
   resolves names from operator config, drives hops through the egress
   socket, re-checks policy on **every redirect hop**, streams the body into
   staging and publishes the capture reference.
3. **Readiness** (optional, loopback). `GET /readyz` returns 200 only when
   the broker is connected, no dependency pause is active and the process is
   not draining. `GET /metrics` returns JSON counters.

## Security model

| Threat | Control |
| --- | --- |
| Open proxy / arbitrary origin | Jobs name a target alias; origins exist only in operator config. The egress socket is private and needs an in-process ticket. The upstream request is rebuilt from the plan. |
| SSRF to internal addresses | vproxy resolves every hop itself. **Every** answer must pass the forbidden-range check (loopback, RFC 1918, CGNAT, link-local and metadata, multicast, reserved, documentation, benchmarking, 6to4/Teredo/NAT64-embedded, IPv4-mapped IPv6, ULA). One bad answer rejects the set. |
| DNS rebinding | The checked address is the one Pingora connects to; Pingora never resolves names. Each redirect hop re-resolves and re-checks. |
| Redirect abuse | A redirect may only reach the target host or its configured `redirect_hosts`, on the same scheme (so never https→http) and port, under the allowed path prefixes. No userinfo, no IP literals. `max_redirects` and the template's `max_fetches` bound the chain. |
| TLS interception / wrong host | OpenSSL verification against the system trust store and a hostname check with a non-empty SNI. A bad certificate is terminal `destination_denied`. The effective minimum TLS version is the system OpenSSL policy (Fedora's DEFAULT policy is TLS 1.2). |
| Credential leakage | Credentials are aliases resolved from 0600 files and sent as a header only to the target's own host, never to redirect hosts or in URLs. Header values are marked sensitive. Recorded response headers redact `set-cookie` and any value echoing a configured secret. Pingora, hyper, h2 and async-nats events above INFO are dropped whatever `RUST_LOG` says, because Pingora's DEBUG output prints raw header values. Tests assert that neither the credential nor the broker token appears in capture metadata, manifests or trace-level logs. |
| Oversized / slow responses | `Content-Length` precheck, a streaming byte ceiling in both Pingora and the worker, and connect, TLS, header, idle and total timeouts. |
| Job-supplied code | None. Instruction templates are operator-pinned data; unsupported steps are rejected explicitly. |

The local-test escape hatches (`test_resolve`, `allow_private_cidrs`,
`test_ca_file`, plaintext `http` targets) are refused unless the config sets
`dangerous_local_test_mode: true`.

## Load behaviour

- **Concurrency:** `limits.max_in_flight` globally and `max_concurrency` per
  target (the target's origin plus its redirect hosts). Queue depth is the
  JetStream consumer's `max_ack_pending`.
- **Memory:** `memory_budget_bytes` is a byte semaphore. A capture reserves
  its declared `Content-Length`, or one full part
  (`buffer_bytes_per_capture`) when the length is unknown, until it is
  staged. A body longer than it declared is aborted immediately. Parts upload
  sequentially, so a capture never holds more than one part.
- **Provider limits:** a token bucket per target (`rate_limit`). Waits over
  5 s go back to JetStream as delayed redeliveries instead of holding slots.
  **429/503** honour `Retry-After` (seconds or HTTP date, clamped to
  `retry_after_cap_seconds`) and put the whole target into cooldown. Other
  5xx, timeouts and truncation back off exponentially with jitter up to
  `max_attempts` deliveries, then become terminal failures.
- **Backpressure:** an object-store or broker failure pauses intake for
  `dependency_pause_seconds` (and `/readyz` reports it). The affected job is
  NAKed, not ACKed. A page response alone is never success: the job is ACKed
  only after JetStream persisted the capture reference, which follows the
  committed body and manifest.
- **Graceful shutdown:** SIGTERM stops intake, lets in-flight captures finish
  within `drain_seconds`, then cancels and NAKs the rest (nothing partial is
  committed). SIGINT stops immediately.

## Staging and exactly-one logical capture

```text
<prefix>/bodies/<capture_id>/<attempt_id>.body   streamed, attempt-unique, immutable
<prefix>/manifests/<capture_id>.json             the CaptureRef, create-only (If-None-Match: *)
```

The manifest is the commit point, and the first one wins. A redelivered job
(for example after a crash before ACK, or when the capture stream was full)
finds the manifest and republishes it **without refetching**. A losing
attempt's body is deleted. vnet independently verifies the staged bytes
against the reference. MinIO/S3 needs conditional-put support, which
`object_store`'s default `ETagMatch` provides.

## HTTPS boundary and the runner listener

There are two acquisition paths with one archive contract.

- **Worker fetches** (above): vproxy makes the HTTPS request itself through
  the private socket and captures the decrypted response.
- **Runner acquisitions** (`listen.runner_egress`, `src/runner_egress.rs`):
  Sact's Vhttp and Vbrowser runners use an authenticated listener as their
  only internet egress, and hand back the response they selected.

```text
runner ──TLS──▶ vproxy runner listener (Pingora ServerApp)
   │  CONNECT host:port + Proxy-Authorization ──▶ policy ──▶ pinned IP ──▶ origin
   │     (TLS runs end to end inside the tunnel; vproxy sees only bytes)
   │  POST /v1/captures (bytes + provenance) ──▶ staged body + manifest
   │                                            ──▶ CaptureRef ──▶ vnet ──▶ WARC + CaptureReceipt
```

A tunnel carries encrypted bytes vproxy can't record, so the runner captures
the response. Responsibilities split as follows:

| vproxy | runner |
| --- | --- |
| Authenticates the runner token (`Bearer`, or Basic `runner:<token>` after a 407 challenge, which is what Chromium sends) | Holds the token in its `http_target` resource (`proxy_token`, `proxy_ca_pem`) |
| Allows `CONNECT` only to the one configured target's host and `redirect_hosts`, on its port; refuses IP literals and other methods (405) | Enforces HTTP path policy and redirects |
| Resolves the name itself, applies the forbidden-range check to every answer, connects to the checked IP | Verifies the origin certificate (TLS end to end) |
| On submission: re-checks URLs, status and content type against the target and `capture_policy`; stages the bytes; verifies the runner's SHA-256; commits the create-only manifest; publishes the `CaptureRef` | Selects the response (a page or a download) and submits its exact bytes and provenance |

The acquisition identity is `fetch_key = blake3(["vproxy.runner.v1",
namespace, target, GET, job_path, user_agent_profile, capture_policy,
template, observation_key])`, so the capture ID follows the usual
`vcapture` derivation. A repeated submission of the same acquisition returns
the committed capture (200) without restaging. Different bytes for the same
acquisition get 409. Vdupe is not involved; its role in this path is a
separate decision.

```json
"listen": {
  "uds_path": "/run/vproxy/egress.sock",
  "runner_egress": {
    "listen_addr": "0.0.0.0:3129",
    "token_file": "/run/secrets/vproxy/runner.token",
    "target": "texas-ethics",
    "tls": { "cert_file": "/run/secrets/vproxy/runner.crt", "key_file": "/run/secrets/vproxy/runner.key" },
    "capture_policy": "pdf",
    "user_agent_profile": "research",
    "template": { "id": "fetch-page", "revision": 1 }
  }
}
```

`tls` is required unless `dangerous_local_test_mode` is set. Runner pods must
have no other internet route; see `scripts/k3s-runner-egress-policy.yaml`.
Not yet done: per-target concurrency and rate limits on tunnels.

## Run it locally

Dependencies come from [`compose.yaml`](compose.yaml): PostgreSQL :5439,
NATS JetStream :4229 and MinIO :9010. The quay.io and docker.io MinIO images
no longer serve anonymous pulls, so the file uses the Chainguard build. With
podman, which needs no compose socket:

```sh
podman run -d --name vcapture-postgres -e POSTGRES_USER=vdupe -e POSTGRES_DB=vdupe \
  -e POSTGRES_PASSWORD=vcapture-local-dev-only -p 127.0.0.1:5439:5432 docker.io/library/postgres:17-alpine
podman run -d --name vcapture-nats -p 127.0.0.1:4229:4222 docker.io/library/nats:2.11-alpine \
  --jetstream --store_dir /data --auth vcapture-local-dev-only
podman run -d --name vcapture-minio -e MINIO_ROOT_USER=vcapture \
  -e MINIO_ROOT_PASSWORD=vcapture-local-dev-only -p 127.0.0.1:9010:9000 cgr.dev/chainguard/minio:latest server /data
```

Then run the end-to-end demo with the real binaries:

```sh
crates/vproxy/scripts/e2e.sh                                       # dedupe + revisit
LOAD_JOBS=20000 crates/vproxy/scripts/e2e.sh                       # burst load
LOAD_JOBS=10000 LOAD_RATE=500 LOAD_BATCH=25 crates/vproxy/scripts/e2e.sh   # paced load
```

The script builds release binaries, creates the buckets and 0600 secret
files, writes a fresh page authority and vproxy config (a new namespace per
run), and starts a local TLS origin (`--example origin`, throwaway CA). It
runs `vdupe migrate`, `page init-streams`, `vnet init-streams`, and the live
`vproxy check` and `vnet check`. It then:

1. submits one page job **twice in the same observation window**, which
   yields `admitted: 1`, one origin fetch and one WARC receipt;
2. submits the **same URL for a later window**, which yields a second
   capture: `admitted: 2`, two origin fetches, two receipts;
3. optionally runs the load generator, prints peak RSS, sends SIGTERM to all
   services and shows their exit codes.

Production-shaped config: [`examples/vproxy.example.json`](examples/vproxy.example.json).
Building needs the OpenSSL development headers. The workspace's
`.cargo/config.toml` sets `OPENSSL_NO_VENDOR=1`, because `pingora-openssl`
forces a vendored OpenSSL build, which in turn requires Perl modules
(`FindBin`, `IPC::Cmd`).

## Tests

```sh
cargo test -p vproxy                         # policy, resolver pinning, limits, staging, config
export VPROXY_TEST_NATS_URL=nats://127.0.0.1:4229 VPROXY_TEST_NATS_TOKEN=vcapture-local-dev-only
export VPROXY_TEST_DATABASE_URL=postgres://vdupe:vcapture-local-dev-only@127.0.0.1:5439/vdupe
cargo test -p vproxy -- --ignored            # egress + full pipeline (filesystem stores)
VPROXY_TEST_S3=1 MINIO_ENDPOINT=http://127.0.0.1:9010 MINIO_ACCESS_KEY=vcapture \
  MINIO_SECRET_KEY=vcapture-local-dev-only MINIO_ALLOW_HTTP=1 \
  cargo test -p vproxy --test pipeline -- --ignored    # same pipeline on MinIO
```

The integration tests run Pingora in-process against a local TLS origin:

- `egress.rs`: refusal of ticketless, forged and `CONNECT` requests; the
  socket's mode; capture fidelity (chunked, gzip kept encoded, HEAD, 404);
  manifest reuse on redelivery; allowed redirects; redirect denials (foreign
  host, downgrade, metadata IP, rebinding, outside prefix, loop); SSRF to
  loopback; certificate hostname mismatch; unknown names and templates;
  credential isolation and redaction (including trace-level logs);
  oversized declared and chunked bodies; header and idle timeouts;
  truncation; bounded 5xx retries; 429 with `Retry-After`; connection reuse
  (20 fetches over ≤ 3 connections); storage outage (paused, then recovered);
  a full capture stream (NAK, then republish without refetch).
- `egress.rs`, second test: SIGTERM drains an in-flight capture; an expired
  drain window cancels with nothing committed; a new instance captures the
  redelivered job exactly once.
- `pipeline.rs`: producer → vdupe → vproxy → vnet with real PostgreSQL and
  JetStream. It covers the same-window dedupe, the second capture for a new
  window, WARC validation from the Parquet row, replay resolving to the
  existing index entry, conflicting bytes and corrupt staging quarantined,
  evidence-store outage (published but not complete until the receipt),
  a full receipt stream after the index commit, and vnet restart.

## Measured (2026-09-30, one workstation)

Setup: release build; PostgreSQL 17, NATS 2.11 and MinIO in podman on a
32-core, 62 GiB host; 8 KiB pages from the local TLS origin; `max_in_flight`
128, target concurrency 64, 2,000 req/s limit; vnet `verify_concurrency` 32.
The origin is local, so these numbers measure **pipeline overhead**, not
internet fetch time. Latency is producer submit → durable receipt received.

| Run | Receipts/s | p50 | p90 | p99 | Peak RSS vproxy / vnet / vdupe |
| --- | --- | --- | --- | --- | --- |
| 5,000 burst (all queued in 14 ms) | 1,204 | 1.78 s | 2.85 s | 4.14 s | 39 / 76 / 15 MiB |
| 20,000 burst | 1,490 | 6.09 s | 11.37 s | 12.28 s | 42 / 86 / 15 MiB |
| 10,000 paced at 500/s | 475 (offered 500) | 0.78 s | 1.22 s | 1.42 s | 41 / 86 / 11 MiB |
| 5,000 paced at 500/s, vnet flush 200 ms | 490 | 0.32 s | 0.48 s | 0.68 s | — |

Every run finished with zero duplicate receipts, zero retries and zero
terminal failures, and all services exited 0 on SIGTERM. Memory stayed flat
as the backlog grew fourfold. Burst latency is queueing. At a steady rate,
latency is dominated by vnet's batch flush interval
(`VNET_BATCH_FLUSH_INTERVAL_MS`, default 1 s): a trade of Parquet file count
against receipt latency. Before vdupe's page relay was batched, the same
5,000-job run managed 63 receipts/s; the relay published about 67 jobs/s,
one transaction each.

## Known limitations and follow-ups

- The Pingora graceful path sleeps the full grace period (`drain_seconds`),
  even when idle.
- Throttling deferrals are JetStream redeliveries, so they count toward
  `max_attempts`. Size it for the provider.
- No sweeper yet for orphaned staged bodies (a lost manifest race or a crash
  before the manifest) or unindexed Parquet rows (a vnet crash between the
  Parquet and index commits). Both are unreachable through the index.
- Only a WARC `response` record is written. Redirect hops live in the
  capture reference (the `capture_ref` Parquet column), not as separate WARC
  records. Upstream is HTTP/1.1 only.
- `PageWork` on the work subject is trusted by NATS subject permissions, like
  vdupe's existing Solana path. It is not signed.
- `evidence_required` is always true in v1. A non-evidence completion path
  would need a vproxy result message.
- Not built here: the Vroster → `PageFetchSubmission` adapter, the Deno
  NATS client dependency, and browser capture.
