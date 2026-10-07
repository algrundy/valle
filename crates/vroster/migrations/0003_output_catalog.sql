-- Small, indexed catalog of committed workflow outputs.
-- Replay is idempotent by (deployment_id, source_job_id, output_index).
-- Authorization filtering isolates tenant outputs from public queries.
CREATE TABLE vroster_output_catalog (
    deployment_id TEXT NOT NULL,
    source_job_id TEXT NOT NULL,
    output_index INTEGER NOT NULL,
    world_id TEXT NOT NULL,
    contract TEXT NOT NULL,
    object_store_id TEXT NOT NULL,
    object_bucket TEXT NOT NULL,
    object_key TEXT NOT NULL,
    object_digest_algo TEXT NOT NULL,
    object_digest_hex TEXT NOT NULL,
    object_size_bytes BIGINT NOT NULL,
    object_media_type TEXT NOT NULL,
    emitted_records BIGINT NOT NULL DEFAULT 1,
    execution_id TEXT NOT NULL,
    trace_id TEXT NOT NULL,
    scope_visibility TEXT NOT NULL,
    tenant_id TEXT,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (deployment_id, source_job_id, output_index)
);

CREATE INDEX vroster_output_catalog_lookup
    ON vroster_output_catalog (contract, scope_visibility, tenant_id, created_at);

CREATE INDEX vroster_output_catalog_world_contract
    ON vroster_output_catalog (world_id, contract, created_at);

CREATE INDEX vroster_output_catalog_execution
    ON vroster_output_catalog (execution_id, trace_id);
