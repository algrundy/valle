cd /home/smackman/flatfoot-intelligence/valle

docker compose run --rm \
  -v /home/smackman/flatfoot-intelligence/vact/fixtures:/upload:ro \
  --entrypoint /bin/sh minio-init \
  -ec 'mc alias set local http://minio:9000 minioadmin minioadmin &&
       mc cp /upload/companies.csv local/valle-evidence/inputs/companies.csv'