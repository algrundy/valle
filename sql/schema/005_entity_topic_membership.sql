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
