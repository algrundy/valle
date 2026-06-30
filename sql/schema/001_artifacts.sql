CREATE DATABASE IF NOT EXISTS gumpla;

CREATE TABLE IF NOT EXISTS gumpla.artifacts
(
    artifact_id String,
    artifact_type LowCardinality(String),
    source_id Nullable(String),

    bucket String,
    object_key String,
    media_type LowCardinality(String),
    content_sha256 String,
    size_bytes UInt64,

    captured_at Nullable(DateTime64(3)),
    observed_at DateTime64(3),
    properties_json String
)
ENGINE = MergeTree
ORDER BY (artifact_type, source_id, observed_at, artifact_id)
SETTINGS allow_nullable_key = 1;
