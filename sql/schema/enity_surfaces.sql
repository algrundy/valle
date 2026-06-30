CREATE TABLE IF NOT EXISTS gumpla.entity_surfaces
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
