export NATS_URL=nats://127.0.0.1:4222
export EXTRACT_NATS_STREAM=VIRGIL_JOBS
export EXTRACT_NATS_CONSUMER=EXTRACT
export EXTRACT_NATS_SUBJECT=virgil.jobs.extract

export MINIO_ENDPOINT=http://127.0.0.1:9000


export MINIO_ACCESS_KEY=virgil
export MINIO_SECRET_KEY=virgil-dev-password
export MINIO_ALLOW_HTTP=true
export VIRGIL_COMPONENT_BUCKET=virgil-components

export EXTRACT_ARTIFACT_CACHE=./target/extract-artifacts
export EXTRACT_MODE=artifact-smoke

cargo run -p extract