export NATS_URL=nats://127.0.0.1:4222
export VWORKER_DEPLOYMENT_ID=local-demo
export VWORKER_INSTANCE_ID=vworker-demo-1
export VWORKER_DESCRIPTOR_KEYS_JSON='{"development":"xKQR+Zx3XnikQ4Xf/U11h65VHRYuapdluLy56hGgOB8="}'
export VWORKER_MINIO_READ_ROUTES='primary:valle-plans,primary:valle-components,primary:valle-evidence'
export VWORKER_OUTPUT_STORE=primary
export VWORKER_OUTPUT_BUCKET=valle-results
export MINIO_ENDPOINT=http://127.0.0.1:9000
export MINIO_REGION=us-east-1
export MINIO_ACCESS_KEY=minioadmin
export MINIO_SECRET_KEY=minioadmin
export MINIO_ALLOW_HTTP=true

cargo run -p vworker -- run \
  --plan-store primary \
  --plan-bucket valle-plans \
  --plan-key deployments/demo/runners/csv/caa90422612ccc32f523ed9dad3a90ab9d066e0db0980d35b904b4721de673cf.json \
  --expected-blake3 caa90422612ccc32f523ed9dad3a90ab9d066e0db0980d35b904b4721de673cf