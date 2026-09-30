#!/usr/bin/env bash
# Local end-to-end demo of the page-capture path with the real binaries:
#   producer (vdupe page submit / loadgen) → vdupe → vproxy (Pingora) → vnet
#
# Prerequisites: PostgreSQL, NATS JetStream and MinIO from
# crates/vproxy/compose.yaml (or equivalent `podman run`s), openssl, curl, python3.
#
#   crates/vproxy/scripts/e2e.sh              # dedupe + revisit demo
#   LOAD_JOBS=2000 crates/vproxy/scripts/e2e.sh   # plus a bounded burst load run
#   LOAD_JOBS=10000 LOAD_RATE=500 LOAD_BATCH=25 crates/vproxy/scripts/e2e.sh   # paced
set -euo pipefail

ROOT=$(cd "$(dirname "$0")/../../.." && pwd)
RUN=${VCAPTURE_DEMO_DIR:-$ROOT/target/vcapture-demo}
RUN_ID=$(date +%s)
NAMESPACE="demo-$RUN_ID"
export DATABASE_URL=${DATABASE_URL:-postgres://vdupe:vcapture-local-dev-only@127.0.0.1:5439/vdupe}
export NATS_URL=${NATS_URL:-nats://127.0.0.1:4229}
NATS_TOKEN=${VCAPTURE_NATS_TOKEN:-vcapture-local-dev-only}
export MINIO_ENDPOINT=${MINIO_ENDPOINT:-http://127.0.0.1:9010}
export MINIO_ACCESS_KEY=${MINIO_ACCESS_KEY:-vcapture}
export MINIO_SECRET_KEY=${MINIO_SECRET_KEY:-vcapture-local-dev-only}
export MINIO_ALLOW_HTTP=${MINIO_ALLOW_HTTP:-1}
ORIGIN_PORT=${ORIGIN_PORT:-8443}
LOAD_JOBS=${LOAD_JOBS:-0}
BIN="$ROOT/target/release"

mkdir -p "$RUN/run" "$RUN/logs"
chmod 700 "$RUN" "$RUN/run"
umask 077
say() { printf '\n\033[1m== %s\033[0m\n' "$*"; }
json() { python3 -c "import json,sys; d=json.load(sys.stdin); print($1)"; }

say "Buckets"
for bucket in vcapture-staging vcapture-evidence; do
  curl -sf -o /dev/null --aws-sigv4 "aws:amz:us-east-1:s3" --user "$MINIO_ACCESS_KEY:$MINIO_SECRET_KEY" \
    -X PUT "$MINIO_ENDPOINT/$bucket" || true
done

say "Build (release)"
cargo build --release -q -p vdupe -p vproxy -p vnet --bins
cargo build --release -q -p vproxy --example origin --example loadgen
BIN_EX="$ROOT/target/release/examples"

say "Secrets (files, mode 0600; never in configs, jobs or logs)"
printf '%s' "$NATS_TOKEN" > "$RUN/nats.token"
[ -f "$RUN/producer.key" ] || openssl rand -hex 32 > "$RUN/producer.key"
printf 'demo-api-key-%s' "$(openssl rand -hex 12)" > "$RUN/docs.key"

say "Operator configuration"
cat > "$RUN/page-authority.json" <<JSON
{
  "namespace": "$NAMESPACE",
  "dataset_revision": "pages-v1",
  "scope": {"visibility": "public"},
  "input_subject": "vcapture.demo.page.submit",
  "work_subject": "vcapture.demo.page.work",
  "receipt_subject": "vcapture.demo.receipt",
  "failure_subject": "vcapture.demo.page.failure",
  "dead_letter_subject": "vcapture.demo.page.dlq",
  "consumer_name": "vdupe-demo",
  "producers": {
    "deno-simple": {
      "key_file": "$RUN/producer.key",
      "targets": ["docs"],
      "user_agent_profiles": ["research"],
      "capture_policies": ["html"],
      "templates": [{"id": "fetch-page", "revision": 1}]
    }
  }
}
JSON
cat > "$RUN/vproxy.json" <<JSON
{
  "schema_version": 1,
  "namespace": "$NAMESPACE",
  "dangerous_local_test_mode": true,
  "nats": {
    "url": "$NATS_URL", "token_file": "$RUN/nats.token",
    "work_subject": "vcapture.demo.page.work",
    "capture_subject": "vcapture.demo.capture",
    "failure_subject": "vcapture.demo.page.failure",
    "consumer_name": "vproxy-demo", "ack_wait_seconds": 60, "max_ack_pending": 512
  },
  "staging": {"url": "s3://vcapture-staging", "prefix": "demo"},
  "listen": {"uds_path": "$RUN/run/egress.sock", "readiness_addr": "127.0.0.1:9180"},
  "limits": {
    "max_in_flight": 128, "memory_budget_bytes": 268435456, "buffer_bytes_per_capture": 5242880,
    "drain_seconds": 5, "dependency_pause_seconds": 2, "pingora_threads": 4,
    "upstream_keepalive_pool_size": 256
  },
  "targets": {
    "docs": {
      "scheme": "https", "host": "upstream.test", "port": $ORIGIN_PORT,
      "redirect_hosts": ["cdn.upstream.test"],
      "allowed_path_prefixes": ["/pages"], "allowed_methods": ["GET", "HEAD"],
      "max_redirects": 3, "credential": "docs-key",
      "max_concurrency": 64, "rate_limit": {"requests_per_second": 2000.0, "burst": 200},
      "timeouts": {"dns_ms": 2000, "connect_ms": 2000, "tls_ms": 4000, "header_ms": 10000, "idle_ms": 10000, "total_ms": 60000},
      "allow_private_cidrs": ["127.0.0.0/8"],
      "test_resolve": {"upstream.test": "127.0.0.1", "cdn.upstream.test": "127.0.0.1"},
      "test_ca_file": "$RUN/origin-ca.pem"
    }
  },
  "user_agent_profiles": {
    "research": {"user_agent": "ValleResearch/1.0 (+https://example.org/contact)", "accept": "text/html,*/*;q=0.8"}
  },
  "capture_policies": {
    "html": {
      "max_response_bytes": 10485760, "capture_statuses": ["200-299", "404", "410"],
      "content_types": ["text/html", "text/plain", "application/json"], "follow_redirects": true,
      "max_attempts": 5, "retry_after_cap_seconds": 120, "backoff_base_ms": 500
    }
  },
  "credentials": {"docs-key": {"header": "x-api-key", "value_file": "$RUN/docs.key"}},
  "templates": [{
    "schema_version": 1, "template": {"id": "fetch-page", "revision": 1},
    "limits": {"max_steps": 1, "max_fetches": 4, "max_total_bytes": 10485760, "max_duration_ms": 60000},
    "steps": [{"op": "fetch_page"}]
  }]
}
JSON
export VNET_NATS_URL=$NATS_URL VNET_NATS_TOKEN_FILE=$RUN/nats.token
export VNET_CAPTURE_SUBJECT=vcapture.demo.capture VNET_RECEIPT_SUBJECT=vcapture.demo.receipt
export VNET_DEAD_LETTER_SUBJECT=vcapture.demo.vnet.dlq VNET_CONSUMER_NAME=vnet-demo
export VNET_STAGING_URL=s3://vcapture-staging VNET_STAGING_PREFIX=demo
export VNET_OUTPUT_URL=s3://vcapture-evidence VNET_OUTPUT_PREFIX=demo/captures VNET_INDEX_PREFIX=demo/index
export VNET_VERIFY_CONCURRENCY=${VNET_VERIFY_CONCURRENCY:-32}
export VNET_BATCH_FLUSH_INTERVAL_MS=${VNET_BATCH_FLUSH_INTERVAL_MS:-1000}
export VDUPE_PAGE_AUTHORITY_FILE=$RUN/page-authority.json
export NATS_TOKEN=$NATS_TOKEN

PIDS=()
cleanup() { for pid in "${PIDS[@]:-}"; do kill -INT "$pid" 2>/dev/null || true; done; }
trap cleanup EXIT

say "Origin (local HTTPS, throwaway CA)"
rm -f "$RUN/origin-ca.pem"
"$BIN_EX/origin" "127.0.0.1:$ORIGIN_PORT" "$RUN/origin-ca.pem" > "$RUN/logs/origin.log" 2>&1 &
PIDS+=($!)
for _ in $(seq 50); do [ -s "$RUN/origin-ca.pem" ] && break; sleep 0.1; done
hits() { curl -s --cacert "$RUN/origin-ca.pem" --resolve "upstream.test:$ORIGIN_PORT:127.0.0.1" \
  "https://upstream.test:$ORIGIN_PORT/__hits" | json "d.get('$1', 0)"; }

say "Migrate, provision development streams, live checks"
"$BIN/vdupe" migrate
"$BIN/vdupe" page init-streams
"$BIN/vnet" init-streams
"$BIN/vproxy" --config "$RUN/vproxy.json" check
"$BIN/vnet" check

say "Start vdupe (page admission), vproxy (Pingora egress), vnet (WARC harvester)"
"$BIN/vdupe" page serve > "$RUN/logs/vdupe.log" 2>&1 & VDUPE_PID=$!; PIDS+=($VDUPE_PID)
"$BIN/vproxy" --config "$RUN/vproxy.json" run > "$RUN/logs/vproxy.log" 2>&1 & VPROXY_PID=$!; PIDS+=($VPROXY_PID)
"$BIN/vnet" run > "$RUN/logs/vnet.log" 2>&1 & VNET_PID=$!; PIDS+=($VNET_PID)
for _ in $(seq 100); do curl -sf http://127.0.0.1:9180/readyz >/dev/null && break; sleep 0.1; done
curl -s http://127.0.0.1:9180/readyz; echo

submission() {
  cat > "$RUN/submission-$1.json" <<JSON
{"schema_version": 1, "producer_id": "deno-simple", "jobs": [{
  "schema_version": 1, "target": "docs", "method": "GET", "path": "/pages/ok",
  "user_agent_profile": "research", "capture_policy": "html",
  "observation_key": "docs-index@$1", "instruction": {"id": "fetch-page", "revision": 1}
}]}
JSON
  echo "$RUN/submission-$1.json"
}
wait_completed() {
  for _ in $(seq 150); do
    if [ "$("$BIN/vdupe" page status "$1" | json "bool(d and d['completed'])")" = True ]; then return 0; fi
    sleep 0.2
  done
  echo "timed out waiting for $1"; exit 1
}

say "Same observation window submitted twice"
FILE=$(submission 2026-09-30T14:00:00Z)
KEY1=$("$BIN/vdupe" page submit "$FILE" --producer-key-file "$RUN/producer.key")
"$BIN/vdupe" page submit "$FILE" --producer-key-file "$RUN/producer.key" >/dev/null
wait_completed "$KEY1"
"$BIN/vdupe" page summary
echo "origin fetches of /pages/ok: $(hits /pages/ok)   (expected 1)"
"$BIN/vdupe" page status "$KEY1" | json "'receipt: capture ' + d['capture_id'][:16] + '… → ' + d['receipt']['parquet']['key'] + ' row ' + str(d['receipt']['parquet']['row']) + ', warc ' + d['receipt']['warc_record_id']"

say "Later observation window of the same URL"
KEY2=$("$BIN/vdupe" page submit "$(submission 2026-09-30T15:00:00Z)" --producer-key-file "$RUN/producer.key")
wait_completed "$KEY2"
"$BIN/vdupe" page summary
echo "origin fetches of /pages/ok: $(hits /pages/ok)   (expected 2)"
"$BIN/vdupe" page status "$KEY2" | json "'receipt: capture ' + d['capture_id'][:16] + '… → ' + d['receipt']['parquet']['key']"

if [ "$LOAD_JOBS" -gt 0 ]; then
  say "Bounded load run: $LOAD_JOBS jobs"
  NATS_TOKEN_FILE=$RUN/nats.token "$BIN_EX/loadgen" --page-authority "$RUN/page-authority.json" \
    --producer deno-simple --key-file "$RUN/producer.key" --jobs "$LOAD_JOBS" \
    --batch "${LOAD_BATCH:-200}" ${LOAD_RATE:+--rate "$LOAD_RATE"} | tee "$RUN/load-report.json"
  curl -s http://127.0.0.1:9180/metrics; echo
fi

say "Peak resident memory (VmHWM)"
for name in vdupe:$VDUPE_PID vproxy:$VPROXY_PID vnet:$VNET_PID; do
  printf '%-7s %s\n' "${name%%:*}" "$(grep VmHWM /proc/${name##*:}/status | awk '{print $2/1024 " MiB"}')"
done

say "Graceful shutdown (SIGTERM)"
kill -TERM $VPROXY_PID $VNET_PID $VDUPE_PID
for name in vproxy:$VPROXY_PID vnet:$VNET_PID vdupe:$VDUPE_PID; do
  if wait "${name##*:}"; then status=0; else status=$?; fi
  echo "${name%%:*} exited with status $status"
done
PIDS=("${PIDS[0]}")
echo "logs: $RUN/logs"
