-- Every deployment is an immutable revision of one world's runtime plan.
-- Lifecycle columns remain mutable so the reconciler can report desired and
-- observed runtime state.
ALTER TABLE system_deployments
    ADD COLUMN revision bigint,
    ADD COLUMN rollback_of uuid REFERENCES system_deployments(id);

-- Preserve existing deployment history in creation order. UUID is the stable
-- tie-breaker for rows created in the same clock tick.
WITH revisions AS (
    SELECT id,
           ROW_NUMBER() OVER (
               PARTITION BY system_id
               ORDER BY created_at, id
           ) AS revision
    FROM system_deployments
)
UPDATE system_deployments AS deployment
SET revision = revisions.revision
FROM revisions
WHERE deployment.id = revisions.id;

ALTER TABLE system_deployments
    ALTER COLUMN revision SET NOT NULL,
    ADD CONSTRAINT system_deployment_revision_positive CHECK (revision > 0);

CREATE UNIQUE INDEX system_deployment_revision
    ON system_deployments (system_id, revision);

-- Runtime lifecycle fields may change, but the identity and plan represented
-- by a revision may not. Rollback therefore inserts a new revision rather
-- than rewriting an old one.
CREATE FUNCTION reject_deployment_revision_mutation()
RETURNS trigger
LANGUAGE plpgsql
AS $$
BEGIN
    IF NEW.id IS DISTINCT FROM OLD.id
       OR NEW.manifest_digest IS DISTINCT FROM OLD.manifest_digest
       OR NEW.system_id IS DISTINCT FROM OLD.system_id
       OR NEW.tenant_id IS DISTINCT FROM OLD.tenant_id
       OR NEW.target_cohort IS DISTINCT FROM OLD.target_cohort
       OR NEW.deployment_plan IS DISTINCT FROM OLD.deployment_plan
       OR NEW.revision IS DISTINCT FROM OLD.revision
       OR NEW.rollback_of IS DISTINCT FROM OLD.rollback_of
       OR NEW.created_at IS DISTINCT FROM OLD.created_at
    THEN
        RAISE EXCEPTION 'deployment revision % is immutable', OLD.id
            USING ERRCODE = 'check_violation';
    END IF;

    RETURN NEW;
END;
$$;

CREATE TRIGGER system_deployment_revision_is_immutable
BEFORE UPDATE ON system_deployments
FOR EACH ROW
EXECUTE FUNCTION reject_deployment_revision_mutation();
