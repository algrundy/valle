# vcapture

Versioned wire contracts for the page-capture path. Plain data plus
validation, no IO. `vdupe`, `vproxy` and `vnet` all depend on this crate, so
the three services can't drift apart on field names or rules.

```text
producer ──PageFetchSubmission (HMAC)──▶ vdupe ──PageWork──▶ vproxy ──CaptureRef──▶ vnet
                                          ▲                     │                    │
                                          └──FetchFailure───────┘                    │
                                          └──CaptureReceipt──────────────────────────┘
```

Every envelope has an explicit `schema_version` and denies unknown fields.
Any change to a field or rule means a new version: consumers reject
versions they don't know.

## Page job (`page::PageFetchJob`, v1)

```json
{
  "schema_version": 1,
  "target": "sec-edgar",
  "method": "GET",
  "path": "/cgi-bin/browse-edgar?action=getcurrent&type=8-K",
  "user_agent_profile": "sec-declared",
  "capture_policy": "html-evidence",
  "observation_key": "edgar-current-8k@2026-09-30T14:00:00Z",
  "instruction": { "id": "fetch-page", "revision": 1 },
  "producer_ref": "deno-run-0192"
}
```

- `target`, `user_agent_profile`, `capture_policy` and `instruction` are
  **names** that vproxy resolves from operator config. A job can't carry an
  origin, URL, header, credential, broker subject or script, because those
  fields don't exist.
- `method` is `GET` or `HEAD`.
- `path` is origin-relative with an optional query. The validator rejects
  scheme-relative (`//host`) and absolute forms, dot segments (raw or `%2e`),
  encoded separators, backslashes, fragments, whitespace and control bytes.
  vproxy then checks the target's allowed path prefixes.
- `observation_key` names the scheduled observation. It decides whether two
  jobs are the same work (see *Identity*). Recommended form:
  `<schedule-id>@<window-start-RFC3339>`.
- `producer_ref` is an opaque correlation ID and is not part of identity.

## Submission and producer authentication (`PageFetchSubmission`, v1)

A producer publishes `{"schema_version":1,"producer_id":"…","jobs":[…]}`
(1–500 jobs, ≤ 1 MiB) to vdupe's page input subject. The NATS header
`Vcapture-Signature: v1=<hex HMAC-SHA256(key, exact payload bytes)>` must be
present. vdupe verifies the MAC in constant time against that producer's key
file, then checks each job against the producer's grant (targets, profiles,
policies, templates). If any check fails, the whole submission goes to the
DLQ with a generic reason.

Because the MAC covers the exact published bytes, neither side has to
canonicalize JSON. A Deno producer needs only WebCrypto. The sketch below
uses the nats.js v3 JSR packages, which are **not yet pinned** in
`deno/deno.json`. The producers are the existing containers; this is not
another worker:

```ts
import { connect, headers } from "jsr:@nats-io/transport-deno";
import { jetstream } from "jsr:@nats-io/jetstream";

const key = new TextEncoder().encode((await Deno.readTextFile(Deno.env.get("VDUPE_PRODUCER_KEY_FILE")!)).trim());
const hmac = await crypto.subtle.importKey("raw", key, { name: "HMAC", hash: "SHA-256" }, false, ["sign"]);

export async function submitPageJobs(jobs: unknown[]) {
  const payload = new TextEncoder().encode(JSON.stringify({ schema_version: 1, producer_id: "deno-simple", jobs }));
  const mac = new Uint8Array(await crypto.subtle.sign("HMAC", hmac, payload));
  const h = headers();
  h.set("Vcapture-Signature", "v1=" + Array.from(mac, (b) => b.toString(16).padStart(2, "0")).join(""));
  const nc = await connect({ servers: Deno.env.get("NATS_URL"), token: Deno.env.get("NATS_TOKEN") });
  await jetstream(nc).publish("valle.yzy.page.submit", payload, { headers: h }); // waits for the JetStream ACK
  await nc.drain();
}
```

## Identity

vdupe computes the fetch key as a BLAKE3 hash over
`("vdupe.page.v1", namespace, dataset_revision, scope, target, method, path,
user_agent_profile, capture_policy, instruction, observation_key)`.

- Retries and duplicate submissions of **one observation** produce the same
  key, so there is one claim and one fetch. This holds even across producers
  or with a different `producer_ref`.
- A **later observation window** of the same URL is a different key, so it is
  new work and a second capture. URL alone is never a permanent dedupe key.
- `capture_id = BLAKE3("vcapture.capture.v1\0" + fetch_key)`. It is stable
  across redeliveries and operator retry generations of the same observation,
  so all attempts resolve to one logical capture.
- `job_id = page-<fetch_key>-<generation>`. It changes only on an explicit
  operator retry and fences stale failures.

## Admitted work (`PageWork`, v1)

Published by vdupe's outbox, with `Nats-Msg-Id` set to `job_id`. It carries
`namespace`, `fetch_key`, `capture_id`, `job_id`, `generation`,
`producer_id`, `evidence_required` (always `true` in v1), the validated
`job`, and `admitted_at`. It never carries response bodies or secrets.

## Capture reference (`capture::CaptureRef`, v1)

vproxy publishes this to vnet only **after** the staged body and its manifest
are committed. `Nats-Msg-Id` is `capture-<capture_id>`.

| Field | Meaning |
| --- | --- |
| `capture_id`, `fetch_key`, `job_id`, `attempt_id` | Identity. `attempt_id` is the attempt whose manifest won. |
| `requested_url`, `effective_url`, `redirects[]` | Safe absolute URLs (no userinfo, no fragment); one entry per followed 3xx. |
| `fetched_at`, `remote_ip`, `protocol` (`HTTP/1.1`), `status` | Response facts. `remote_ip` is the pinned, policy-checked address. |
| `response_headers` | `[name, value]` pairs, names lowercase, values ISO-8859-1-decoded bytes. `Transfer-Encoding` is never recorded. |
| `redacted_headers` | Names whose values were replaced with `[redacted by vproxy]` (session cookies, or any header echoing a configured secret). |
| `content_type`, `content_encoding` | Copied from the recorded headers. |
| `body` | `{store:"staging", key:"bodies/<capture_id>/<attempt>.body", size, sha256}` |

**Representation rule:** `body` holds exactly the message body after
transfer decoding. Content coding (for example gzip) is kept as received and
declared by `content_encoding`. If `Content-Length` was recorded, it equals
`body.size` (vproxy refuses to commit otherwise). vnet can therefore frame a
valid WARC `response` record from the headers and bytes without guessing.

## Receipt (`CaptureReceipt`, v1) and failure (`FetchFailure`, v1)

vnet emits a receipt only after the WARC record, its Parquet file and the
capture-ID index entry are durable. It contains the identity, `warc_record_id`,
payload and record SHA-256 and sizes, `parquet {store,key,row}`, `index_key`
and `committed_at`. vdupe marks a page fetch complete **only** on this receipt.

vproxy emits `FetchFailure {code, detail}` when an admitted fetch can't
produce evidence without operator action. `detail` never contains secrets or
body bytes. Codes: `unknown_target`, `unknown_user_agent_profile`,
`unknown_capture_policy`, `unsupported_instruction`, `not_authorized`,
`path_denied`, `destination_denied`, `redirect_denied`, `too_many_redirects`,
`status_not_captured`, `content_type_denied`, `response_too_large`,
`truncated`, `retries_exhausted`.

## Instruction sets (`instructions`, v1)

Jobs reference a template by `{id, revision}`. Steps and limits
(`max_steps`, `max_fetches` including redirect hops, `max_total_bytes`,
`max_duration_ms`) come from operator config and are bounded by hard
ceilings. Steps are data (`{"op": "fetch_page"}`) and never code. Only
`fetch_page` executes in v1; the reserved names (`follow_link`, `paginate`,
`submit_form`, `wait`, `extract`, `script`, `evaluate`) fail as
*unsupported*, any other name fails as *unknown*, and multi-step sequences
are rejected. vproxy's `InstructionExecutor` trait is the extension point.
