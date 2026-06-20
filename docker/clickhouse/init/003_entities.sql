CREATE TABLE IF NOT EXISTS gumpla.entities
(
    entity_id String,
    entity_type LowCardinality(String),
    canonical_name String,

    source_kind LowCardinality(String),
    source_id String,
    source_entity_id Nullable(String),

    confidence Float32,
    first_seen DateTime64(3),
    last_seen DateTime64(3),

    properties_json String
)
ENGINE = ReplacingMergeTree(last_seen)
ORDER BY (entity_type, entity_id);
