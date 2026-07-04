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

    provenance_json String,
    props_json String,
    flags_json String,

    observed_at DateTime64(3)
)
ENGINE = MergeTree
ORDER BY (family, name, subject_type, subject_id, predicate, observed_at, fact_id);
