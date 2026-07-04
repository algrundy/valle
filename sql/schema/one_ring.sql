CREATE TABLE gumpla.facts
(
    fact_id String,
    fact_family LowCardinality(String),   -- identity, relation, measurement, mention, signal, artifact
    fact_type LowCardinality(String),     -- sec_reported_measurement, entity_name, document_mention

    subject_type LowCardinality(String),
    subject_id String,

    predicate LowCardinality(String),

    object_type LowCardinality(String),
    object_id Nullable(String),

    value_string Nullable(String),
    value_number Nullable(Float64),
    value_unit Nullable(String),
    value_date Nullable(DateTime64(3)),

    source_kind LowCardinality(String),
    source_id String,
    artifact_id Nullable(String),
    document_id Nullable(String),
    evidence_ref String,

    confidence Float32,
    observed_at DateTime64(3),

    context_json String,
    properties_json String,
    flags Array(String)
)
ENGINE = MergeTree
ORDER BY (fact_family, fact_type, subject_type, subject_id, predicate, observed_at, fact_id);
