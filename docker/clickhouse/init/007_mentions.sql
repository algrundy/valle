CREATE TABLE IF NOT EXISTS gumpla.mentions
(
    mention_id String,

    artifact_id String,
    document_id String,

    surface_text String,
    normalized_text String,

    entity_type LowCardinality(String),
    candidate_entity_id Nullable(String),

    extractor LowCardinality(String),
    source LowCardinality(String),
    confidence Float32,

    char_start UInt64,
    char_end UInt64,

    evidence_ref String,
    observed_at DateTime64(3),

    properties_json String
)
ENGINE = MergeTree
ORDER BY (entity_type, normalized_text, document_id, mention_id)
SETTINGS allow_nullable_key = 1;
