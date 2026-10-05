# Snoop: local request timelines

Snoop stores Sact progress events in a JetStream stream and replays them by the
`x-request-id` returned by the service. This first slice is for a small local
investigation: it lets you see `accepted → preparing → reading → writing →
complete`, or the last stage and a safe error code on failure. A request with
no terminal event is reported as `incomplete` rather than silently called done.
Snoop is observation only; it never acknowledges work or decides what runs next.

Start Snoop against the local JetStream instance:

```sh
cd /home/smackman/flatfoot-intelligence/valle
cargo run -p snoop -- \
  --nats-url nats://127.0.0.1:4229 \
  --nats-token-file target/vcapture-demo/nats.token \
  serve --listen 127.0.0.1:8088
```

If your NATS instance has no token, omit `--nats-token-file`. The server creates
`VALLE_SNOOP_PROGRESS_V1` with seven-day retention. Run Vtrace with
`SNOOP_URL=http://127.0.0.1:8088`; its deployment config must permit at least
`lifecycle` progress (the checked-in Vtrace config permits `detailed`). Vtrace
checks Snoop readiness at startup when that URL is set. A trace request emits
lifecycle progress by default; set `"progress":"detailed"` for counters.

After a trace, copy its `x-request-id` response header. Replay the timeline:

```sh
cargo run -p snoop -- \
  --nats-url nats://127.0.0.1:4229 \
  --nats-token-file target/vcapture-demo/nats.token \
  timeline <x-request-id>
```

The same data is available at `GET /v1/timelines/{request_id}` for a future Vapi
or Vux view. `POST /v1/events` accepts the typed progress event; it is a local
service endpoint without user authentication, so bind it only to loopback or a
private service network.

Events contain IDs, stages, counters and stable public failure codes. They do
not contain addresses, transaction bodies, provider URLs, credentials or private
backend errors. For deeper failure detail, match the request ID in Vtrace's
private logs. Progress is best-effort after startup: if Snoop becomes unavailable
mid-run, Vtrace warns in its logs and continues the trace; the timeline may then
be incomplete. Raw evidence and operational run state remain separate concerns.
ClickHouse indexing and cross-service event types can be added after this path
has been used on real runs.
