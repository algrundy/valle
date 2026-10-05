-- Operator-registered transform definitions for resident transform services.
--
-- A revision is immutable: its exact bytes, BLAKE3 digest, and declared
-- contracts never change once written, and it is never deleted, because a
-- queued job or a retry may still name it by digest. Which revision a
-- transform id currently resolves to is a separate pointer that an operator
-- may move transactionally; moving it never rewrites a revision.
CREATE TABLE transform_revisions (
    tenant_id text NOT NULL,
    space_id text NOT NULL,
    transform_id text NOT NULL,
    revision integer NOT NULL CHECK (revision > 0),
    digest text NOT NULL CHECK (digest ~ '^[0-9a-f]{64}$'),
    definition bytea NOT NULL
        CHECK (octet_length(definition) BETWEEN 1 AND 262144),
    input_contract text NOT NULL,
    output_contract text NOT NULL,
    registered_by text NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (tenant_id, space_id, transform_id, revision),
    -- Exact-digest resolution for queued jobs; the bytes embed id and
    -- revision, so one digest can only ever name one revision.
    UNIQUE (tenant_id, space_id, digest)
);

CREATE FUNCTION reject_transform_revision_mutation() RETURNS trigger AS $$
BEGIN
    RAISE EXCEPTION 'transform revisions are immutable'
        USING ERRCODE = 'integrity_constraint_violation';
END;
$$ LANGUAGE plpgsql;

CREATE TRIGGER transform_revisions_are_immutable
    BEFORE UPDATE OR DELETE ON transform_revisions
    FOR EACH ROW EXECUTE FUNCTION reject_transform_revision_mutation();

-- The one revision each transform id currently resolves to.
CREATE TABLE transform_active_revisions (
    tenant_id text NOT NULL,
    space_id text NOT NULL,
    transform_id text NOT NULL,
    revision integer NOT NULL,
    activated_by text NOT NULL,
    activated_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (tenant_id, space_id, transform_id),
    FOREIGN KEY (tenant_id, space_id, transform_id, revision)
        REFERENCES transform_revisions (tenant_id, space_id, transform_id, revision)
);

-- Monotonic per-namespace catalog generation. A transform service polls this
-- one small row per bound namespace and reloads its snapshot only when the
-- value moves. Bumped by trigger in the same transaction as the change.
CREATE TABLE transform_catalog_generations (
    tenant_id text NOT NULL,
    space_id text NOT NULL,
    generation bigint NOT NULL CHECK (generation > 0),
    changed_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (tenant_id, space_id)
);

CREATE FUNCTION bump_transform_catalog_generation() RETURNS trigger AS $$
BEGIN
    INSERT INTO transform_catalog_generations (tenant_id, space_id, generation)
    VALUES (NEW.tenant_id, NEW.space_id, 1)
    ON CONFLICT (tenant_id, space_id) DO UPDATE
    SET generation = transform_catalog_generations.generation + 1,
        changed_at = now();
    RETURN NULL;
END;
$$ LANGUAGE plpgsql;

CREATE TRIGGER transform_revision_changes_catalog
    AFTER INSERT ON transform_revisions
    FOR EACH ROW EXECUTE FUNCTION bump_transform_catalog_generation();

CREATE TRIGGER transform_activation_changes_catalog
    AFTER INSERT OR UPDATE ON transform_active_revisions
    FOR EACH ROW EXECUTE FUNCTION bump_transform_catalog_generation();

-- The exact revision a scheduled transform job was pinned to, written in the
-- same transaction as its job and outbox rows. The idempotency scope keeps a
-- replayed request on its original digest even after activation moves.
CREATE TABLE transform_job_selections (
    job_id uuid PRIMARY KEY REFERENCES jobs (id),
    world_id text NOT NULL,
    binding_id text NOT NULL,
    scope_key text NOT NULL,
    idempotency_key text NOT NULL,
    request_digest text NOT NULL,
    tenant_id text NOT NULL,
    space_id text NOT NULL,
    transform_id text NOT NULL,
    revision integer NOT NULL,
    digest text NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    UNIQUE (world_id, binding_id, scope_key, idempotency_key),
    FOREIGN KEY (tenant_id, space_id, transform_id, revision)
        REFERENCES transform_revisions (tenant_id, space_id, transform_id, revision)
);
