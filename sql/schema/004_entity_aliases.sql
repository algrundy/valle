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
