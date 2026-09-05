# vgate

Release-registration gate for Virgil components. `vactl` (and eventually
`sact`) POST a signed `ComponentRelease` here; vgate verifies it and is the
system of record for "this component/version exists and is trusted."

Everything downstream — vworkers pulling components to execute — trusts
what's registered here. That makes this the actual supply-chain gate its
name implies, not just a database-write forwarder, which is why the
security checks below aren't optional scaffolding to fill in later.

## What a request has to survive

`POST /v1/component-releases` with header `Authorization: Bearer <token>`,
header `Idempotency-Key: <descriptor digest>`, and the signed
`ComponentRelease` JSON as the body (exactly what `vactl`'s `handoff_release`
already sends — see `vact/tools/vactl/src/handoff.rs`).

1. **Bearer token → publisher identity.** The token is hashed (blake3) and
   compared against configured publishers in constant time. This says "a
   caller vgate was configured to trust sent this," nothing about whether
   the release itself is legitimate.
2. **`release.validate()`** — the same schema/shape check `vact` runs
   client-side, run again here because a valid bearer token doesn't make
   the request body trustworthy.
3. **`Idempotency-Key` must equal the descriptor digest**, not just be
   present — otherwise a caller could use an unrelated key to make two
   different releases look like retries of each other, or the reverse.
4. **Ed25519 signature verification against a trusted keyring.** This is
   the actual integrity control. `signing_key_id` must be one vgate holds
   the public key for, and the signature must verify against the exact
   bytes `valle_core::releases::descriptor_signature_payload` produces —
   the same helper `vactl`'s `ReleaseSigner` signs with. A valid bearer
   token from a compromised or misrouted publisher is **not** enough to
   register a component on its own; it also has to be signed by a key
   vgate trusts. Keep the token and the signing key operationally separate
   (different holders/rotation if you can manage it) — that's the point of
   having both.
5. **Digest-keyed idempotency / duplicate detection.** Releases are stored
   keyed by the content-addressed descriptor digest. A retried publish of
   the exact same release returns `200 already_registered` instead of
   erroring or double-writing. Two different release bodies somehow
   sharing a digest (shouldn't be possible with blake3, but checked
   anyway) is a hard `409`.
6. **Persisted to SQLite**, then a structured audit line is logged
   (publisher id, component id/version, digest, signing key id — never the
   token or any secret material).

Anything that fails any of these gets a specific status code (401/403/409/
422/etc.) and a generic message; the *reason* for an internal failure is
logged server-side only, never put in the response body.

## Before you can run this for real

**`valle-core` isn't in the bundle I was given**, so `vact`'s Cargo.toml
tells me it lives at `../valle-lean/crates/core` relative to `vact/`, and
`vgate/Cargo.toml` here assumes the same relative path from a sibling
`vgate/` directory:

```
workspace-root/
  vact/
  vgate/        <- this crate
  valle-lean/
    crates/core/
  vworker/
```

If vgate ends up somewhere else in your tree, fix the `path =` in
`Cargo.toml`. I could not run `cargo check`/`cargo build` against your real
`valle-core` in this environment (no network access to crates.io from
here, and the real crate wasn't in the zip either way) — I wrote this
against every `valle_core::*` call I could directly observe in `vact`'s
source (`publisher.rs`, `handoff.rs`, `descriptor.rs`), and separately
type-checked the rest of this crate's own logic against a hand-written
stub reproducing that observed API surface. That's solid evidence for the
calls I copied, but it's not the same as compiling against the real thing.
**Run `cargo check` yourself as the first step** and expect to fix small
mismatches, not a redesign. The one gap I couldn't verify at all:

- **`ComponentRelease`/`ComponentDescriptor`/`SignedObjectRef`/`ObjectRef`
  need to derive `serde::Deserialize`, not just `Serialize`.** Vact only
  ever *sends* these types, so I only ever saw them serialized. If
  valle-core doesn't derive `Deserialize` on them yet, add it there —
  that's the right place for it (vgate isn't the only future consumer
  that'll need to read this JSON back).

## Running it

```sh
# One-time: generate a signing keypair and a publisher token hash.
cargo run --bin vgate -- keygen --key-id development
cargo run --bin vgate -- hash-token 'pick-a-real-token-here'

cp config/vgate.example.toml vgate.toml
# paste the two outputs above into vgate.toml, then:

cargo run --bin vgate -- serve --config vgate.toml
```

Point `vactl` at it the same way the existing README already documents:

```sh
export VACT_RELEASE_ENDPOINT=http://127.0.0.1:8443/v1/component-releases
export VACT_RELEASE_TOKEN='pick-a-real-token-here'   # the raw token, not the hash
export VACT_RELEASE_ALLOW_HTTP=true                  # only because this is the local-dev bind above
export VACT_SIGNING_KEY_ID=development
export VACT_SIGNING_SECRET_KEY='<secret_key_base64 from vgate keygen>'

cargo run -p vactl -- publish ...
```

## TLS — the two real options

You said you weren't sure what needs to happen here, so, plainly:

- **Reverse proxy in front (recommended to start).** Run Caddy (or nginx,
  or Traefik) on the box, point it at a real hostname, let it get and
  renew a Let's Encrypt cert automatically, and have it forward to vgate
  on `127.0.0.1`. vgate then runs with `allow_http = true` and never
  touches a certificate. This is the standard, low-maintenance answer for
  a solo-operated service and is what I'd default to for the pilot. Cert
  rotation becomes something Caddy does, not something vgate's code has to
  get right.
- **Native TLS in vgate** (`tls_cert`/`tls_key` in `vgate.toml`, loaded via
  `rustls`). Useful if vgate is genuinely standalone with no proxy in
  front. For local development, a self-signed cert is enough:
  `openssl req -x509 -newkey rsa:2048 -nodes -keyout key.pem -out cert.pem -days 365 -subj '/CN=localhost'`.
  For anything real without a proxy, you're back to managing renewal
  yourself (`certbot` + a reload) — which is exactly the operational
  burden the reverse-proxy option avoids.

Either way, `vgate.toml`'s validation refuses to let `allow_http = true`
bind to anything but a loopback address, so a plaintext listener can't
accidentally end up reachable from outside the box.

## Storage: SQLite now, on purpose, not by accident

`ReleaseStore` (`src/store.rs`) is a small trait specifically so the
SQLite implementation isn't load-bearing for the design — it's there so
you have a genuinely durable registry running today with zero extra
infrastructure (no Postgres to stand up first). Restarting vgate does not
lose registrations; that part is real. When you're ready to move this onto
Postgres (matches the `read_postgres` host capability already in the
descriptor schema, so it's presumably in play elsewhere in Valle already),
only a new `impl ReleaseStore for PostgresStore` and the one line in
`main.rs` that constructs the store need to change — `routes.rs` doesn't
know or care which backend it's talking to.

## Moving this to gRPC later

You mentioned probably moving to gRPC. The handler logic
(`routes::register_release` and `routes::authenticate`) deliberately
doesn't touch axum types beyond the initial header/body extraction — it's
plain functions taking a `ComponentRelease`, a token, and an
`AppState`. When you swap the transport, the bearer-token → publisher-id
lookup, the Ed25519 verification, and the idempotency/storage logic move
into a `tonic` service method largely as-is; what actually gets rewritten
is the thin extraction layer at the top of `post_component_release` and
the TLS/listener setup in `main.rs` (tonic has its own rustls integration,
similar shape to what's here). Worth deciding then whether you also want
mTLS for that transition — gRPC's ecosystem makes client-cert auth less
awkward than bearer tokens if you'd rather stop hashing tokens by hand at
that point; I didn't build toward that now since it's a bigger design
decision than this scaffold should make for you.

## What I deliberately left alone

- **Rate limiting / abuse protection** beyond the body size cap and
  request timeout. Fine for a handful of known publishers (your pilot's
  shape); revisit if this ever takes traffic from anything you don't
  control.
- **Metrics/Snoop integration.** Structured `tracing` lines are there and
  ready to ship somewhere (they're already the shape Snoop presumably
  wants — publisher id, component id/version, digest, signing key id, one
  line per outcome) but I didn't wire an actual exporter since I don't
  know what Snoop expects to receive them as yet.
- **Listing/lookup endpoints** (e.g. "what versions of X are registered").
  Only the write path vact needs today is here; add read routes against
  the same `ReleaseStore` trait when something needs them.
