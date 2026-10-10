pub const INSERT_MANIFEST: &str = r#"
INSERT INTO system_manifests
    (digest, source_digest, source_size,
     manifest_size, manifest, manifest_bytes)
VALUES ($1, $2, $3, $4, $5, $6)
ON CONFLICT (digest) DO NOTHING
"#;

pub const INSERT_MANIFEST_SYSTEM: &str = r#"
INSERT INTO system_manifest_systems (manifest_digest, system_id, ordinal)
VALUES ($1, $2, $3)
ON CONFLICT (manifest_digest, system_id) DO NOTHING
"#;

pub const INSERT_NODE: &str = r#"
INSERT INTO system_nodes
    (manifest_digest, node_id, node_kind, system_id, detail)
VALUES ($1, $2, $3, $4, $5)
ON CONFLICT DO NOTHING
"#;

pub const INSERT_EDGE: &str = r#"
INSERT INTO system_edges (manifest_digest, system_id, contract, producer, consumer)
VALUES ($1, $2, $3, $4, $5)
ON CONFLICT DO NOTHING
"#;

pub const INSERT_RESOURCE_OWNER: &str = r#"
INSERT INTO system_resource_owners
    (manifest_digest, system_id, resource, owner_id, owner_kind)
VALUES ($1, $2, $3, $4, $5)
ON CONFLICT DO NOTHING
"#;

pub const INSERT_SYSTEM_DEPLOYMENT: &str = r#"
INSERT INTO system_deployments
    (id, manifest_digest, system_id, tenant_id, deployment_plan, revision,
     rollback_of, target_cohort, desired_state, activation_state, status)
-- Every deployment starts life as a candidate: staged and health-verified
-- before it may take over routing authority for its world.
VALUES ($1, $2, $3, $4, $5, $6, $7, 'default', 'running', 'candidate', 'planned')
"#;

pub const INSERT_DEPLOYMENT_WORKER: &str = r#"
INSERT INTO deployment_workers
    (deployment_id, manifest_digest, worker_id, worker_kind,
     minimum_replicas, baseline_replicas, maximum_replicas, desired_replicas,
     input_subject, output_subject, plan_bucket, plan_key, plan_digest, status)
VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14)
"#;

pub const INSERT_JOB: &str =
    "INSERT INTO jobs (id,execution_id,system,scope,payload) VALUES ($1,$2,$3,$4,$5)";

pub const INSERT_SUBMISSION: &str = r#"
INSERT INTO virlang_submissions
    (id, source, source_digest, profile, author_plane, tenant_id,
     submitted_by, idempotency_key)
VALUES ($1, $2, $3, $4, $5, $6, $7, $8)
ON CONFLICT (submitted_by, idempotency_key) DO NOTHING
RETURNING id, status, source_digest
"#;

pub const INSERT_COMPOSITION_SUBMISSION: &str = r#"
INSERT INTO composition_submissions
    (submission_id, space_id, composition_id, revision, content_digest,
     composition_digest, world_id, catalog_digest)
VALUES ($1, $2, $3, $4, $5, $6, $7, $8)
"#;

pub const INSERT_SCHEDULED_JOB: &str = "INSERT INTO scheduled_job_idempotency \
     (job_id, world_id, binding_id, scope_key, idempotency_key, request_digest) \
     VALUES ($1, $2, $3, $4, $5, $6)";

pub const INSERT_DISPATCH: &str =
    "INSERT INTO dispatch_outbox (id,job_id,subject,payload) VALUES ($1,$2,$3,$4)";

pub const UPSERT_ACTIVE_SYSTEM_PLAN: &str = r#"
INSERT INTO active_ecs_system_plans (world_id, system_id, plan_digest, plan, deployment_id, activated_at)
VALUES ($1, $2, $3, $4, $5, now())
ON CONFLICT (world_id, system_id) DO UPDATE
SET plan_digest = EXCLUDED.plan_digest, plan = EXCLUDED.plan,
    deployment_id = EXCLUDED.deployment_id, activated_at = now()
"#;

pub const REGISTER_RELEASE: &str = r#"
INSERT INTO component_releases (component_id, version, abi, release)
VALUES ($1, $2, $3, $4)
ON CONFLICT (component_id, version) DO UPDATE
SET release = component_releases.release
WHERE component_releases.release = EXCLUDED.release
"#;

pub const INSERT_RUNTIME_INSTANCE: &str = r#"
INSERT INTO runtime_instances
    (deployment_id, worker_id, replica, runtime_kind, instance_id, instance_name)
VALUES ($1, $2, $3, $4, $5, $6)
ON CONFLICT (deployment_id, worker_id, replica) DO UPDATE
SET runtime_kind = EXCLUDED.runtime_kind,
    instance_id = EXCLUDED.instance_id,
    instance_name = EXCLUDED.instance_name,
    observed_at = now()
"#;

pub const INSERT_RUNTIME_EVENT_INBOX: &str = r#"
INSERT INTO runtime_event_inbox
    (event_id, deployment_id, worker_id, instance_id, sequence, occurred_at, payload)
VALUES ($1, $2, $3, $4, $5, $6, $7)
ON CONFLICT (event_id) DO NOTHING
RETURNING event_id
"#;

pub const UPSERT_RUNTIME_OBSERVATION: &str = r#"
INSERT INTO runtime_observations
    (deployment_id, worker_id, instance_id, instance_name, runtime_kind, replica,
     plan_digest, status, last_sequence, last_event_at, last_seen_at, last_error)
VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $10, $11)
ON CONFLICT (deployment_id, worker_id, instance_id) DO UPDATE
SET instance_name = EXCLUDED.instance_name,
    runtime_kind = EXCLUDED.runtime_kind,
    replica = EXCLUDED.replica,
    plan_digest = EXCLUDED.plan_digest,
    status = EXCLUDED.status,
    last_sequence = EXCLUDED.last_sequence,
    last_event_at = EXCLUDED.last_event_at,
    last_seen_at = EXCLUDED.last_seen_at,
    last_error = EXCLUDED.last_error
"#;

// A revision is written once. A conflicting id/revision (or digest) inserts
// nothing; the caller then compares stored bytes and rejects any difference.
pub const INSERT_TRANSFORM_REVISION: &str = r#"
INSERT INTO transform_revisions
    (tenant_id, space_id, transform_id, revision, digest, definition,
     input_contract, output_contract, registered_by)
VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)
ON CONFLICT DO NOTHING
"#;

pub const INSERT_TRANSFORM_JOB_SELECTION: &str = r#"
INSERT INTO transform_job_selections
    (job_id, world_id, binding_id, scope_key, idempotency_key, request_digest,
     tenant_id, space_id, transform_id, revision, digest)
VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)
"#;
