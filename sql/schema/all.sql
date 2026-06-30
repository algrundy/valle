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

CREATE TABLE IF NOT EXISTS gumpla.entities
(
    entity_id String,
    entity_type String,
    canonical_name String,
    artifact_id String,
    source_kind String,
    source_id String,
    external_id Nullable(String),
    confidence Float32,
    observed_at DateTime64(3),
    properties_json String
)
ENGINE = ReplacingMergeTree(observed_at)
ORDER BY (entity_type, entity_id);

CREATE TABLE IF NOT EXISTS gumpla.entity_aliases
(
    alias_id String,
    entity_id String,
    entity_type LowCardinality(String),

    alias String,
    normalized_alias String,
    alias_type LowCardinality(String),

    source_type LowCardinality(String),
    source_id String,
    confidence Float32,

    observed_at DateTime64(3),
    properties_json String
)
ENGINE = ReplacingMergeTree(observed_at)
ORDER BY (entity_type, normalized_alias, entity_id, alias_id)
SETTINGS allow_nullable_key = 1;
CREATE TABLE IF NOT EXISTS gumpla.entity_topic_membership
(
    membership_id String,
    entity_id String,
    entity_type LowCardinality(String),

    topic_id String,
    topic_type LowCardinality(String),

    confidence Float32,
    source_type LowCardinality(String),
    source_id String,

    observed_at DateTime64(3),
    properties_json String
)
ENGINE = ReplacingMergeTree(observed_at)
ORDER BY (topic_id, entity_type, entity_id, membership_id)
SETTINGS allow_nullable_key = 1;

CREATE TABLE IF NOT EXISTS gumpla.facts
(
    fact_id String,

    fact_type LowCardinality(String),

    artifact_id String,

    subject_type LowCardinality(String),
    subject_id String,

    predicate LowCardinality(String),

    object_type LowCardinality(String),
    object_id String,

    value_string Nullable(String),
    value_number Nullable(Float64),
    value_unit Nullable(String),
    value_date Nullable(DateTime64(3)),

    confidence Float32,

    source_kind LowCardinality(String),
    source_id String,

    evidence_ref String,

    observed_at DateTime64(3),

    properties_json String
)
ENGINE = MergeTree
ORDER BY (fact_type, subject_id, predicate, observed_at, fact_id)
SETTINGS allow_nullable_key = 1;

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

CREATE TABLE IF NOT EXISTS gumpla.task_runs
(
    task_run_id String,
    task_type LowCardinality(String),
    task_status LowCardinality(String),

    artifact_id Nullable(String),
    source_id Nullable(String),

    started_at DateTime64(3),
    finished_at Nullable(DateTime64(3)),

    rows_read UInt64,
    rows_written UInt64,

    error_message Nullable(String),
    properties_json String
)
ENGINE = MergeTree
ORDER BY (task_type, task_status, started_at, task_run_id)
SETTINGS allow_nullable_key = 1;

CREATE TABLE IF NOT EXISTS gumpla.entity_surfaces
(
    entity_id String,
    entity_type LowCardinality(String),

    canonical_name String,
    display_name String,

    aliases Array(String),
    topics Array(String),
    jurisdictions Array(String),

    source_ids Array(String),

    first_seen DateTime64(3),
    last_seen DateTime64(3),

    fact_count UInt64,
    mention_count UInt64,

    entropy_score Nullable(Float64),
    cooccurrence_score Nullable(Float64),
    depth_score Nullable(Float64),

    properties String
)
ENGINE = MergeTree
ORDER BY (entity_type, entity_id);


-- Analysis helpers. These are intentionally normal views for now.
-- Materialize later when the query patterns stabilize.

CREATE VIEW IF NOT EXISTS gumpla.entity_document_counts AS
SELECT
    entity_type,
    candidate_entity_id AS entity_id,
    countDistinct(document_id) AS document_count,
    count() AS mention_count
FROM gumpla.mentions
WHERE candidate_entity_id IS NOT NULL
GROUP BY entity_type, entity_id;

CREATE VIEW IF NOT EXISTS gumpla.mention_surface_counts AS
SELECT
    entity_type,
    normalized_text,
    countDistinct(document_id) AS document_count,
    count() AS mention_count,
    avg(confidence) AS avg_confidence
FROM gumpla.mentions
GROUP BY entity_type, normalized_text;

CREATE VIEW IF NOT EXISTS gumpla.targeted_stance_counts AS
SELECT
    target_entity_id,
    target_surface_text,
    polarity,
    countDistinct(document_id) AS document_count,
    count() AS signal_count,
    avg(score) AS avg_score
FROM gumpla.document_signals
WHERE signal_type = 'stance'
GROUP BY target_entity_id, target_surface_text, polarity;
