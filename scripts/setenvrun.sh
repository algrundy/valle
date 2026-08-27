export NATS_URL=nats://127.0.0.1:4222
export EXTRACT_NATS_STREAM=valle_JOBS
export EXTRACT_NATS_CONSUMER=EXTRACT
export EXTRACT_NATS_SUBJECT=valle.jobs.extract

export MINIO_ENDPOINT=http://127.0.0.1:9000


export MINIO_ACCESS_KEY=valle
export MINIO_SECRET_KEY=valle-dev-password
export MINIO_ALLOW_HTTP=true
export valle_COMPONENT_BUCKET=valle-components

export EXTRACT_ARTIFACT_CACHE=./target/extract-artifacts
export EXTRACT_MODE=artifact-smoke

cargo run -p extract