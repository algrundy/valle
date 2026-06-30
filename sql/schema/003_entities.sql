-- CREATE TABLE IF NOT EXISTS gumpla.entities
-- (
--     entity_id String,
--     entity_type LowCardinality(String),
--     canonical_name String,
--     artifact_id String,

--     source_kind LowCardinality(String),
--     source_id String,
--     external_id Nullable(String),

--     confidence Float32,
--     observed_at DateTime64(3),

--     properties_json String
-- )
-- ENGINE = ReplacingMergeTree(observed_at)
-- ORDER BY (entity_type, entity_id);

CREATE TABLE IF NOT EXISTS  gumpla.entities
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
ENGINE = MergeTree
ORDER BY (entity_type, entity_id);
