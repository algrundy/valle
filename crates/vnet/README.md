# vnet

The capture harvester. vnet turns vproxy's staged captures into durable WARC
evidence and emits the receipt that lets vdupe mark an evidence-required
fetch complete.

It replaces the earlier ephemeral core-NATS subscription and in-memory chunk
assembler. vproxy now streams each body into an immutable staged object and
publishes a small capture reference (see
[`crates/vcapture`](../vcapture/README.md)) only after that object and its
manifest are committed. vnet verifies finished objects; it never
reassembles chunks.

## Per capture reference

1. **Consume** from a durable, explicit-ACK JetStream pull consumer.
2. **Validate** the reference (schema, identity, staged-key shape and store).
   The reference can only point into vnet's configured staging store and
   prefix.
3. **Replay check**: look up `<index_prefix>/<capture_id>.json`. With the same
   payload digest and size, re-emit the stored receipt and ACK. With different
   bytes, **quarantine**: a repeated capture ID with different bytes is an
   error.
4. **Verify** by streaming the staged object, checking size and SHA-256
   against the reference (mismatch → quarantine), bounded by
   `max_capture_bytes`. A missing object is retried, then quarantined after
   `missing_object_attempts` deliveries.
5. **Build a WARC/1.1 `response` record**, deterministically:
   - the record ID is derived from the capture ID and the date is the fetch
     time, so a replay is byte-identical;
   - the block is `HTTP/1.1 <status> <reason>`, the recorded headers, a blank
     line, then the exact staged bytes;
   - it carries `WARC-Payload-Digest` and `WARC-Block-Digest` (`sha256:`
     base32), `WARC-Target-URI` (the effective URL), `WARC-IP-Address` and
     `Valle-Capture-Id`.

   The record is then **parsed back** with the `warc` crate and every framing
   and digest field is re-checked before it can be committed.
6. **Batch** the record into a Parquet file in the evidence store. The file
   flushes on `batch_max_rows`, `batch_max_bytes`, the flush interval, or
   shutdown.
7. **Index**: create `<index_prefix>/<capture_id>.json` with create-only
   semantics, pointing at `{parquet key, row}`. If the entry already exists
   with the same bytes, that entry wins and the new row is an orphan.
8. **Receipt**: publish a `CaptureReceipt` (`Nats-Msg-Id:
   receipt-<capture_id>`) and wait for JetStream persistence, **then** ACK
   the reference.

Failures are handled as follows:

| Failure | Effect |
| --- | --- |
| Evidence store rejects the Parquet flush | Batch kept in memory, deliveries held open with progress ACKs, intake paused, flush retried. |
| Index write fails | References NAKed. The redelivery re-commits and indexes; the earlier row becomes an unindexed orphan. |
| Receipt stream unavailable | The index is already committed, so the reference is NAKed and its redelivery resolves as a replay that re-emits the receipt. |
| Corrupt or conflicting data | DLQ record (reason, capture ID, source sequence, first 64 KiB), then terminate the delivery. |

Every path resolves to **one logical capture per capture ID**, because the
index, not the Parquet file list, is authoritative.

## Parquet schema

`capture_id, fetch_key, job_id, attempt_id, namespace, target_uri,
fetched_at (ms), status_code, content_type, payload_sha256, payload_bytes,
warc_record_id, warc_record (binary), capture_ref (JSON)`.

Key layout: `<output_prefix>/YYYY/MM/DD/<uuidv7>.parquet`. Redirect hops and
redacted-header names live in `capture_ref`.

## Commands

```sh
vnet init-streams   # dev: file-backed, discard-new capture/receipt/DLQ streams
vnet check          # live: broker streams, staging readable, evidence write/read/delete probe
vnet run            # until SIGTERM/SIGINT; drains verifications and commits the pending batch first
```

Configuration is flags or environment variables (`vnet run --help`). Stores
take `file:///dir` or `s3://bucket`, with S3 credentials from `MINIO_ENDPOINT`,
`MINIO_ACCESS_KEY`, `MINIO_SECRET_KEY`, `MINIO_REGION` and `MINIO_ALLOW_HTTP`
(shared with vworker). The NATS token is read from `VNET_NATS_TOKEN_FILE`
(mode 0600); it is never passed as a value.

Memory is bounded by roughly
`verify_concurrency × max_capture_bytes + batch_max_bytes`, and the
un-ACKed backlog by `max_ack_pending`. The flush interval trades Parquet file
count against receipt latency; see the measurements in the
[vproxy README](../vproxy/README.md#measured-2026-09-30-one-workstation).

## Tests

`cargo test -p vnet` covers WARC determinism, byte binding and base32. The
durable paths (replay, conflict, corrupt staging, evidence-store outage,
receipt-stream outage, restart) run in `crates/vproxy/tests/pipeline.rs`
against real JetStream, on both the filesystem and MinIO.
