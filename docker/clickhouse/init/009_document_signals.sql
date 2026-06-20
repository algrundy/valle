CREATE TABLE IF NOT EXISTS gumpla.document_signals
(
    signal_id String,

    artifact_id String,
    document_id String,

    signal_type LowCardinality(String),
    target_entity_id Nullable(String),
    target_surface_text Nullable(String),

    polarity LowCardinality(String),
    score Float32,

    extractor LowCardinality(String),
    evidence_ref String,

    observed_at DateTime64(3),
    properties_json String
)
ENGINE = MergeTree
ORDER BY (signal_type, target_entity_id, polarity, score, document_id, signal_id)
SETTINGS allow_nullable_key = 1;
