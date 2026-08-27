-- ECS v3 authoritative state. A tram is an identity within one world;
-- components are inert data; systems produce atomically applied commands.

CREATE TABLE ecs_worlds (
    world_id text PRIMARY KEY,
    tenant_id text,
    manifest_digest text NOT NULL REFERENCES system_manifests(digest),
    revision bigint NOT NULL DEFAULT 0 CHECK (revision >= 0),
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now()
);

CREATE TABLE ecs_trams (
    world_id text NOT NULL REFERENCES ecs_worlds(world_id) ON DELETE CASCADE,
    tram_id text NOT NULL,
    generation bigint NOT NULL DEFAULT 1 CHECK (generation > 0),
    alive boolean NOT NULL DEFAULT true,
    created_revision bigint NOT NULL CHECK (created_revision >= 0),
    removed_revision bigint,
    PRIMARY KEY (world_id, tram_id),
    CHECK (removed_revision IS NULL OR removed_revision >= created_revision)
);

CREATE TABLE ecs_component_instances (
    world_id text NOT NULL,
    tram_id text NOT NULL,
    component_type text NOT NULL,
    schema_version integer NOT NULL CHECK (schema_version > 0),
    revision bigint NOT NULL CHECK (revision > 0),
    media_type text NOT NULL,
    payload bytea,
    object_ref jsonb,
    PRIMARY KEY (world_id, tram_id, component_type),
    FOREIGN KEY (world_id, tram_id) REFERENCES ecs_trams(world_id, tram_id) ON DELETE CASCADE,
    CHECK ((payload IS NULL) <> (object_ref IS NULL))
);

CREATE INDEX ecs_components_by_composition
    ON ecs_component_instances (world_id, component_type, tram_id);
CREATE INDEX ecs_components_changed_since
    ON ecs_component_instances (world_id, component_type, revision);

CREATE TABLE ecs_component_changes (
    world_id text NOT NULL REFERENCES ecs_worlds(world_id) ON DELETE CASCADE,
    revision bigint NOT NULL CHECK (revision > 0),
    tram_id text NOT NULL,
    component_type text NOT NULL,
    operation text NOT NULL CHECK (operation IN ('set', 'remove', 'spawn', 'despawn')),
    system_id text NOT NULL,
    occurred_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (world_id, revision, tram_id, component_type, operation)
);

CREATE TABLE ecs_system_runs (
    id uuid PRIMARY KEY,
    world_id text NOT NULL REFERENCES ecs_worlds(world_id) ON DELETE CASCADE,
    system_id text NOT NULL,
    input_revision bigint NOT NULL CHECK (input_revision >= 0),
    committed_revision bigint,
    idempotency_key text NOT NULL,
    status text NOT NULL CHECK (status IN ('queued', 'running', 'committed', 'retry', 'dead_letter')),
    query_batch_ref jsonb,
    command_buffer jsonb,
    last_error text,
    created_at timestamptz NOT NULL DEFAULT now(),
    UNIQUE (world_id, system_id, idempotency_key)
);

CREATE INDEX ecs_system_runs_pending
    ON ecs_system_runs (world_id, status, created_at)
    WHERE status IN ('queued', 'retry');

-- Exact query/read/write authority for each activated ECS system. `plan`
-- contains the immutable compatibility runner plus its `ecs_systems` entries.
CREATE TABLE active_ecs_system_plans (
    world_id text NOT NULL,
    system_id text NOT NULL,
    plan_digest text NOT NULL,
    plan jsonb NOT NULL,
    activated_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (world_id, system_id)
);
