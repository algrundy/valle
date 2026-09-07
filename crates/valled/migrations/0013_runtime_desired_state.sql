-- Add explicit desired state and lifecycle timestamps to deployments.
-- PostgreSQL is the authoritative record of whether a deployment should be running
-- or stopped, while status tracks the current observed phase.
ALTER TABLE system_deployments
    ADD COLUMN desired_state text NOT NULL DEFAULT 'running'
        CHECK (desired_state IN ('running', 'stopped')),
    ADD COLUMN runtime_error text,
    ADD COLUMN stop_requested_at timestamptz,
    ADD COLUMN stopped_at timestamptz;

-- Ensure existing stopped deployments have their desired_state set to 'stopped'.
UPDATE system_deployments
SET desired_state = 'stopped',
    stopped_at = COALESCE(stopped_at, created_at)
WHERE status = 'stopped';

-- If historical data contains multiple running deployments for a world, keep only
-- the newest deployment running and mark older ones stopped so the unique index succeeds.
WITH ranked AS (
    SELECT id, ROW_NUMBER() OVER (PARTITION BY system_id ORDER BY created_at DESC, id DESC) as rn
    FROM system_deployments
    WHERE desired_state = 'running'
)
UPDATE system_deployments
SET desired_state = 'stopped',
    status = 'stopped',
    stopped_at = COALESCE(stopped_at, created_at)
WHERE id IN (SELECT id FROM ranked WHERE rn > 1);

-- At most one deployment for a world may have desired_state = 'running'.
CREATE UNIQUE INDEX one_running_deployment_per_world
ON system_deployments (system_id)
WHERE desired_state = 'running';

