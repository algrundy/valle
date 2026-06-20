CREATE TABLE IF NOT EXISTS gumpla.documents
(
    document_id String,
    artifact_id String,
    source_id Nullable(String),

    document_type LowCardinality(String),
    title Nullable(String),
    language LowCardinality(String),

    text_ref String,
    text_sha256 String,
    text_bytes UInt64,

    extracted_by LowCardinality(String),
    extracted_at DateTime64(3),
    observed_at DateTime64(3),

    properties_json String
)
ENGINE = MergeTree
ORDER BY (document_type, source_id, observed_at, document_id)
SETTINGS allow_nullable_key = 1;
