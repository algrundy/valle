pub const RESOLVE_RELEASE: &str = r#"
SELECT release FROM component_releases
WHERE component_id=$1
  AND (($2::text IS NOT NULL AND version=$2) OR ($2 IS NULL AND active))
LIMIT 1
"#;

pub const RELEASE_EXISTS: &str =
    "SELECT EXISTS(SELECT 1 FROM component_releases WHERE component_id=$1 AND version=$2)";

pub const SELECT_ACTIVE_SYSTEM_PLAN: &str =
    "SELECT plan FROM active_ecs_system_plans WHERE world_id = $1 AND system_id = $2";

pub const LOCK_WORLD_DEPLOYMENTS: &str = "SELECT pg_advisory_xact_lock(hashtextextended($1, 0))";

pub const SELECT_NEXT_DEPLOYMENT_REVISION: &str = r#"
SELECT COALESCE(MAX(revision), 0) + 1
FROM system_deployments
WHERE system_id = $1
"#;

pub const SELECT_SUBMISSION_BY_IDEMPOTENCY_KEY: &str = r#"
SELECT id, status, source_digest, profile, author_plane, tenant_id
FROM virlang_submissions
WHERE submitted_by = $1 AND idempotency_key = $2
"#;

pub const SELECT_SUBMISSION_STATUS: &str = r#"
SELECT id, status, profile, author_plane, tenant_id, submitted_by,
       source_digest, manifest_digest, diagnostics,
       created_at, claimed_at, completed_at
FROM virlang_submissions
WHERE id = $1
"#;

pub const SELECT_SUBMISSION_DEPLOYMENTS: &str = r#"
SELECT id, system_id, revision, rollback_of, status, created_at
FROM system_deployments
WHERE manifest_digest = $1
ORDER BY system_id, revision
"#;

pub const SELECT_SUBMISSION_RUNNERS: &str = r#"
SELECT deployment_id, worker_id, worker_kind,
       plan_bucket, plan_key, plan_digest, status, last_error
FROM deployment_workers
WHERE manifest_digest = $1
ORDER BY deployment_id, worker_id
"#;

// Deliberately excludes activation_state = 'candidate': a candidate mid
// staging is owned by the daemon's own stage/actuate/verify/promote
// pipeline, and must not be probed or "repaired" by a concurrent manual
// `valled reconcile`/undeploy pass.
pub const SELECT_ACTIVE_DEPLOYMENTS: &str = r#"
SELECT id, system_id, desired_state, status, deployment_plan, runtime_error, created_at
FROM system_deployments
WHERE (status != 'stopped' OR desired_state != 'stopped')
  AND activation_state != 'candidate'
  AND ($1::text IS NULL OR system_id = $1)
  AND ($2::uuid IS NULL OR id = $2)
ORDER BY created_at, id
"#;

pub const SELECT_ACTIVE_DEPLOYMENT_FOR_WORLD: &str = r#"
SELECT id FROM system_deployments
WHERE system_id = $1 AND activation_state = 'active'
"#;

pub const SELECT_DRAINING_DEPLOYMENTS: &str = r#"
SELECT id, system_id, desired_state, status, deployment_plan, runtime_error, created_at
FROM system_deployments
WHERE activation_state = 'draining'
ORDER BY created_at, id
"#;

pub const SELECT_DEPLOYMENT_WORKERS_FOR_RECONCILE: &str = r#"
SELECT deployment_id, worker_id, desired_replicas, plan_digest, status, last_error
FROM deployment_workers
WHERE deployment_id = $1
ORDER BY worker_id
"#;

pub const COUNT_RUNNING_DEPLOYMENTS_FOR_WORLD: &str = r#"
SELECT COUNT(*) FROM system_deployments
WHERE system_id = $1 AND desired_state = 'running'
"#;

pub const COUNT_UNFINISHED_DEPLOYMENTS_FOR_WORLD: &str = r#"
SELECT COUNT(*) FROM system_deployments
WHERE system_id = $1 AND (desired_state != 'stopped' OR status != 'stopped')
"#;

pub const SELECT_RUNNING_DEPLOYMENT_IDS: &str = r#"
SELECT id FROM system_deployments
WHERE desired_state = 'running'
"#;

pub const SELECT_DEPLOYMENT_STATE: &str = r#"
SELECT id, system_id, desired_state, status, runtime_error
FROM system_deployments
WHERE id = $1
"#;

pub const SELECT_DEPLOYMENT_FOR_RUNTIME_EVENT: &str = r#"
SELECT id, system_id, desired_state, status
FROM system_deployments
WHERE id = $1
"#;

pub const SELECT_RUNNER_FOR_RUNTIME_EVENT: &str = r#"
SELECT worker_id, desired_replicas, plan_digest
FROM deployment_workers
WHERE deployment_id = $1 AND worker_id = $2
"#;

pub const SELECT_RUNTIME_OBSERVATION_FOR_UPDATE: &str = r#"
SELECT last_sequence, last_seen_at
FROM runtime_observations
WHERE deployment_id = $1 AND worker_id = $2 AND instance_id = $3
FOR UPDATE
"#;

pub const SELECT_RUNNER_OBSERVATION_COUNTS: &str = r#"
SELECT status, COUNT(*) AS count
FROM runtime_observations
WHERE deployment_id = $1 AND worker_id = $2
GROUP BY status
"#;

pub const SELECT_RUNNER_STATUSES_FOR_DEPLOYMENT: &str = r#"
SELECT status, desired_replicas
FROM deployment_workers
WHERE deployment_id = $1
"#;

pub const SELECT_LATEST_FAILED_OBSERVATION_ERROR: &str = r#"
SELECT last_error
FROM runtime_observations
WHERE deployment_id = $1 AND worker_id = $2 AND status = 'failed' AND last_error IS NOT NULL
ORDER BY last_event_at DESC
LIMIT 1
"#;

pub const SELECT_RUNNER_DESIRED_REPLICAS: &str = r#"
SELECT desired_replicas
FROM deployment_workers
WHERE deployment_id = $1 AND worker_id = $2
"#;

pub const SELECT_REPLICA_OBSERVATION_STATUS: &str = r#"
SELECT status
FROM runtime_observations
WHERE deployment_id = $1 AND worker_id = $2 AND replica = $3
ORDER BY last_event_at DESC
LIMIT 1
"#;

pub const SELECT_ACTIVE_RUNTIME_OBSERVATIONS: &str = r#"
SELECT deployment_id, worker_id, instance_id, last_sequence, last_seen_at
FROM runtime_observations
WHERE status != 'stopped'
"#;
