cd /home/smackman/flatfoot-intelligence/valle

export MINIO_ENDPOINT=http://127.0.0.1:9000
export MINIO_REGION=us-east-1
export MINIO_ACCESS_KEY=minioadmin
export MINIO_SECRET_KEY=minioadmin
export MINIO_ALLOW_HTTP=true

cargo run -p vworker -- check \
  --plan-store primary \
  --plan-bucket valle-plans \
  --plan-key deployments/demo/runners/csv/caa90422612ccc32f523ed9dad3a90ab9d066e0db0980d35b904b4721de673cf.json \
  --expected-blake3 caa90422612ccc32f523ed9dad3a90ab9d066e0db0980d35b904b4721de673cf