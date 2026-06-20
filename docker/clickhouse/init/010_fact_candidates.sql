CREATE TABLE IF NOT EXISTS gumpla.fact_candidates
(
    fact_candidate_id String,

    candidate_type LowCardinality(String),

    subject_surface_text Nullable(String),
    subject_entity_id Nullable(String),
    subject_type LowCardinality(String),

    predicate LowCardinality(String),

    object_surface_text Nullable(String),
    object_entity_id Nullable(String),
    object_type LowCardinality(String),

    value_string Nullable(String),
    value_number Nullable(Float64),
    value_date Nullable(DateTime64(3)),

    confidence Float32,
    extractor LowCardinality(String),

    artifact_id String,
    document_id String,
    evidence_ref String,

    observed_at DateTime64(3),
    properties_json String
)
ENGINE = MergeTree
ORDER BY (candidate_type, subject_entity_id, predicate, confidence, fact_candidate_id)
SETTINGS allow_nullable_key = 1;
