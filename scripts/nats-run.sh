cd /home/smackman/flatfoot-intelligence/valle

docker compose run --rm \
  --entrypoint nats nats-init \
  --server nats://nats:4222 \
  pub valle.worlds.demo.csv.runs \
  "$(jq -c . /home/smackman/flatfoot-intelligence/valle/scripts/unit-of-work.json)"