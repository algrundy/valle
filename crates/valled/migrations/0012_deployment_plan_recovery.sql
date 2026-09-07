-- Keep the exact immutable deployment plan needed to repair runtime drift.
-- Existing rows remain observable but cannot be restarted automatically;
-- newly activated deployments always store the plan that was actuated.
ALTER TABLE system_deployments
    ADD COLUMN deployment_plan jsonb;
