CREATE TABLE IF NOT EXISTS gumpla.facts
(
    fact_id String,

    family LowCardinality(String),
    name LowCardinality(String),

    subject_type LowCardinality(String),
    subject_id String,
    subject_name Nullable(String),

    predicate LowCardinality(String),

    object_type Nullable(String),
    object_id Nullable(String),
    object_name Nullable(String),

    value_string Nullable(String),
    value_number Nullable(Float64),
    value_unit Nullable(String),
    value_date Nullable(DateTime64(3)),

    confidence Float32,

    artifact_id Nullable(String),
    document_id Nullable(String),
    source_ids Array(String),
    evidence_refs Array(String),

    observed_at DateTime64(3),

    props_json String,
    flags Array(String),
    gazetteers Array(String)
)
ENGINE = MergeTree
ORDER BY
(
    fact_family,
    fact_type,
    subject_type,
    subject_id,
    predicate,
    observed_at,
    fact_id
);
