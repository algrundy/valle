-- Staged deployment activation. `desired_state` continues to answer only
-- "should this deployment's runtime exist?" `activation_state` answers a
-- separate question: "is this revision receiving work?" A new revision is
-- staged as a candidate, health-verified while the current revision keeps
-- serving, and only takes over routing authority once promoted.
ALTER TABLE system_deployments
    ADD COLUMN activation_state text;

UPDATE system_deployments
SET activation_state =
    CASE
        WHEN desired_state = 'running' THEN 'active'
        ELSE 'inactive'
    END;
-- Safe: one_running_deployment_per_world (0013) already guarantees at most
-- one 'running' row per system_id, so at most one row per world becomes
-- 'active' here.

ALTER TABLE system_deployments
    ALTER COLUMN activation_state SET NOT NULL,
    ADD CONSTRAINT system_deployment_activation_state
        CHECK (
            activation_state IN (
                'candidate',
                'active',
                'draining',
                'inactive'
            )
        ),
    ADD CONSTRAINT system_deployment_state_consistency
        CHECK (
            (
                desired_state = 'running'
                AND activation_state IN ('candidate', 'active', 'draining')
            )
            OR
            (
                desired_state = 'stopped'
                AND activation_state = 'inactive'
            )
        );

-- Multiple revisions may now run simultaneously (one active, one draining,
-- at most one candidate), so the single-running-deployment index no longer
-- fits. Routing authority (activation_state = 'active') and staging slots
-- (activation_state = 'candidate') are each still exclusive per world.
DROP INDEX one_running_deployment_per_world;

CREATE UNIQUE INDEX one_active_deployment_per_world
    ON system_deployments (system_id)
    WHERE activation_state = 'active';

CREATE UNIQUE INDEX one_candidate_deployment_per_world
    ON system_deployments (system_id)
    WHERE activation_state = 'candidate';

-- Trace scheduling authority directly to the deployment revision that
-- installed it.
ALTER TABLE active_ecs_system_plans
    ADD COLUMN deployment_id uuid
        REFERENCES system_deployments(id);

UPDATE active_ecs_system_plans AS plan
SET deployment_id = deployment.id
FROM system_deployments AS deployment
WHERE deployment.system_id = plan.world_id
  AND deployment.activation_state = 'active';

ALTER TABLE active_ecs_system_plans
    ALTER COLUMN deployment_id SET NOT NULL;

-- Submissions now pass through a 'deploying' phase between compilation and
-- promotion: plans are published and candidate rows are staged, but nothing
-- has yet proven healthy enough to take over routing.
ALTER TABLE virlang_submissions
    DROP CONSTRAINT virlang_submissions_status_check;

ALTER TABLE virlang_submissions
    ADD CONSTRAINT virlang_submissions_status_check
        CHECK (status IN ('pending', 'compiling', 'compiled', 'rejected', 'deploying'));
