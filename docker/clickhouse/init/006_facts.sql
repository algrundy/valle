CREATE TABLE IF NOT EXISTS gumpla.facts
(
    fact_id String,

    fact_type LowCardinality(String),

    subject_type LowCardinality(String),
    subject_id String,

    predicate LowCardinality(String),

    object_type LowCardinality(String),
    object_id String,

    value_string Nullable(String),
    value_number Nullable(Float64),
    value_date Nullable(DateTime64(3)),

    confidence Float32,

    source_type LowCardinality(String),
    source_id String,

    artifact_id String,
    evidence_ref String,

    observed_at DateTime64(3),

    properties_json String
)
ENGINE = MergeTree
ORDER BY (fact_type, subject_id, predicate, observed_at, fact_id);
