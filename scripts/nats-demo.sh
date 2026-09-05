docker compose run --rm --entrypoint nats nats-init \
  --server nats://nats:4222 stream add VALLE_RUNS \
  --subjects 'valle.worlds.*.*.runs' \
  --storage file --retention work --discard old --defaults

docker compose run --rm --entrypoint nats nats-init \
  --server nats://nats:4222 stream add VALLE_COMMANDS \
  --subjects 'valle.worlds.*.*.commands' \
  --storage file --retention limits --discard old --defaults

docker compose run --rm --entrypoint nats nats-init \
  --server nats://nats:4222 stream add VALLE_RUN_DLQ \
  --subjects 'valle.worlds.*.*.runs.dead' \
  --storage file --retention limits --discard old --defaults

docker compose run --rm --entrypoint nats nats-init \
  --server nats://nats:4222 stream add VALLE_AUDIT_V3 \
  --subjects 'valle.audit.>' \
  --storage file --retention limits --discard old --defaults

docker compose run --rm --entrypoint nats nats-init \
  --server nats://nats:4222 consumer add \
  VALLE_RUNS vworker-demo-csv \
  --filter valle.worlds.demo.csv.runs \
  --ack explicit --pull --deliver all --max-deliver=-1 --defaults