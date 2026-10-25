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

pub const SELECT_COMPOSITION_SOURCE_BY_SUBMISSION: &str = r#"
SELECT space_id, composition_id, revision, content_digest,
       composition_digest, world_id, catalog_digest
FROM composition_submissions
WHERE submission_id = $1
"#;

pub const SELECT_LATEST_COMPOSITION_SOURCE: &str = r#"
SELECT space_id, composition_id, revision, content_digest,
       composition_digest, world_id, catalog_digest
FROM composition_submissions
WHERE space_id = $1 AND composition_id = $2
ORDER BY created_at DESC, revision DESC
LIMIT 1
"#;

/// Deployments name a manifest, not a submission. The submission that
/// produced a deployment is the latest one for that manifest created no
/// later than the deployment itself.
pub const SELECT_COMPOSITION_SOURCE_BY_DEPLOYMENT: &str = r#"
SELECT cs.space_id, cs.composition_id, cs.revision, cs.content_digest,
       cs.composition_digest, cs.world_id, cs.catalog_digest
FROM system_deployments d
JOIN virlang_submissions s
  ON s.manifest_digest = d.manifest_digest AND s.created_at <= d.created_at
JOIN composition_submissions cs ON cs.submission_id = s.id
WHERE d.id = $1
ORDER BY s.created_at DESC
LIMIT 1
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
WHERE (desired_state = 'running' OR status = 'stopping'
       OR (status = 'failed' AND stopped_at IS NULL))
  AND activation_state != 'candidate'
  AND ($1::text IS NULL OR system_id = $1)
  AND ($2::uuid IS NULL OR id = $2)
ORDER BY created_at, id
"#;

pub const SELECT_ACTIVE_DEPLOYMENT_FOR_WORLD: &str = r#"
SELECT id FROM system_deployments
WHERE system_id = $1 AND activation_state = 'active'
"#;

pub const SELECT_ACTIVE_DEPLOYMENT_PLAN_FOR_WORLD: &str = r#"
SELECT deployment_plan FROM system_deployments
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

pub const SELECT_ACTIVE_RUNTIME_OBSERVATIONS: &str = r#"
SELECT deployment_id, worker_id, instance_id, last_sequence, last_seen_at
FROM runtime_observations
WHERE status != 'stopped'
"#;

pub const SELECT_TRANSFORM_REVISION: &str = r#"
SELECT transform_id, revision, digest, input_contract, output_contract, definition
FROM transform_revisions
WHERE tenant_id = $1 AND space_id = $2 AND transform_id = $3 AND revision = $4
FOR SHARE
"#;

pub const SELECT_TRANSFORM_REVISION_BY_DIGEST: &str = r#"
SELECT transform_id, revision, digest, input_contract, output_contract, definition
FROM transform_revisions
WHERE tenant_id = $1 AND space_id = $2 AND digest = $3
"#;

// FOR SHARE on the pointer: an activation racing a schedule waits for it, so
// the digest a job is pinned to was active when that job committed.
pub const SELECT_ACTIVE_TRANSFORM_REVISION: &str = r#"
SELECT revision.transform_id, revision.revision, revision.digest,
       revision.input_contract, revision.output_contract, revision.definition
FROM transform_active_revisions AS active
JOIN transform_revisions AS revision
  USING (tenant_id, space_id, transform_id, revision)
WHERE active.tenant_id = $1 AND active.space_id = $2 AND active.transform_id = $3
FOR SHARE OF active
"#;

pub const ACTIVE_COMPATIBLE_TRANSFORM_EXISTS: &str = r#"
SELECT EXISTS (
    SELECT 1
    FROM transform_active_revisions AS active
    JOIN transform_revisions AS revision
      USING (tenant_id, space_id, transform_id, revision)
    WHERE active.tenant_id = $1 AND active.space_id = $2
      AND revision.input_contract = $3 AND revision.output_contract = $4
)
"#;

pub const SELECT_TRANSFORM_CATALOG_GENERATION: &str = r#"
SELECT generation FROM transform_catalog_generations
WHERE tenant_id = $1 AND space_id = $2
"#;

pub const LOCK_TRANSFORM_JOB_IDEMPOTENCY: &str =
    "SELECT pg_advisory_xact_lock(hashtextextended($1, 0))";

pub const SELECT_SCHEDULED_JOB: &str = r#"
SELECT selection.job_id, selection.request_digest,
       outbox.id AS dispatch_id, outbox.subject, outbox.payload, outbox.created_at
FROM scheduled_job_idempotency AS selection
JOIN dispatch_outbox AS outbox ON outbox.job_id = selection.job_id
WHERE selection.world_id = $1 AND selection.binding_id = $2
  AND selection.scope_key = $3 AND selection.idempotency_key = $4
"#;

pub const SELECT_TRANSFORM_JOB_SELECTION: &str = r#"
SELECT selection.job_id, selection.request_digest,
       outbox.id AS dispatch_id, outbox.subject, outbox.payload, outbox.created_at
FROM transform_job_selections AS selection
JOIN dispatch_outbox AS outbox ON outbox.job_id = selection.job_id
WHERE selection.world_id = $1 AND selection.binding_id = $2
  AND selection.scope_key = $3 AND selection.idempotency_key = $4
"#;

// Service-lane authority: the native runtime lives in the promoted
// deployment's plan, not in the WASM release registry.
pub const SELECT_ACTIVE_DEPLOYMENT_FOR_SYSTEM: &str = r#"
SELECT plan.plan_digest, deployment.id, deployment.deployment_plan
FROM active_ecs_system_plans AS plan
JOIN system_deployments AS deployment ON deployment.id = plan.deployment_id
WHERE plan.world_id = $1 AND plan.system_id = $2
  AND deployment.activation_state = 'active'
"#;
