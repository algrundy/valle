CREATE TABLE IF NOT EXISTS gumpla.keyword_hits
(
    keyword_hit_id String,

    artifact_id String,
    document_id String,

    keyword String,
    keyword_type LowCardinality(String),

    score Float32,

    extractor LowCardinality(String),
    evidence_ref String,

    observed_at DateTime64(3),
    properties_json String
)
ENGINE = MergeTree
ORDER BY (keyword_type, keyword, score, document_id, keyword_hit_id)
SETTINGS allow_nullable_key = 1;
