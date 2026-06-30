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
