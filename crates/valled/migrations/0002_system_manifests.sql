CREATE TABLE system_manifests (
    digest text PRIMARY KEY,
    subsystem_id text NOT NULL,
    source_bucket text NOT NULL,
    source_key text NOT NULL,
    source_digest text NOT NULL,
    source_size bigint NOT NULL CHECK (source_size >= 0),
    manifest_bucket text NOT NULL,
    manifest_key text NOT NULL,
    manifest_size bigint NOT NULL CHECK (manifest_size >= 0),
    manifest jsonb NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now()
);

CREATE TABLE system_nodes (
    manifest_digest text NOT NULL REFERENCES system_manifests(digest),
    node_id text NOT NULL,
    node_kind text NOT NULL,
    subsystem_id text NOT NULL,
    detail jsonb NOT NULL,
    PRIMARY KEY (manifest_digest, node_id)
);

CREATE TABLE system_edges (
    manifest_digest text NOT NULL REFERENCES system_manifests(digest),
    contract text NOT NULL,
    producer text NOT NULL,
    consumer text NOT NULL,
    PRIMARY KEY (manifest_digest, contract, producer, consumer)
);

CREATE TABLE system_resource_owners (
    manifest_digest text NOT NULL REFERENCES system_manifests(digest),
    resource text NOT NULL,
    owner_id text NOT NULL,
    owner_kind text NOT NULL,
    PRIMARY KEY (manifest_digest, resource)
);

CREATE TABLE system_deployments (
    id uuid PRIMARY KEY,
    manifest_digest text NOT NULL REFERENCES system_manifests(digest),
    tenant_id text NOT NULL,
    target_cohort text NOT NULL,
    status text NOT NULL DEFAULT 'requested',
    created_at timestamptz NOT NULL DEFAULT now()
);

CREATE TABLE control_outbox (
    id uuid PRIMARY KEY,
    subject text NOT NULL,
    payload jsonb NOT NULL,
    attempts integer NOT NULL DEFAULT 0,
    available_at timestamptz NOT NULL DEFAULT now(),
    claimed_by uuid,
    claimed_until timestamptz,
    last_error text,
    published_at timestamptz,
    created_at timestamptz NOT NULL DEFAULT now()
);

CREATE INDEX unpublished_control_outbox ON control_outbox (available_at, created_at)
WHERE published_at IS NULL;
