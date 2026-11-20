use std::{str::FromStr, time::Duration};

use anyhow::{Context, Result, ensure};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use sqlx::{
    PgPool, Row,
    postgres::{PgConnectOptions, PgPoolOptions},
};
use uuid::Uuid;

use crate::{
    config::RosterSettings,
    model::{TargetBatch, TargetInput, TargetJob},
    workflow::{DispatchPayload, plan_result},
};
use valle_core::{
    components::ContractId,
    context::DataScope,
    jobs::TypedObjectRef,
    objects::{ContentDigest, DigestAlgorithm, ObjectRef},
    transport::ResultEnvelope,
    workflow::{CAPTURE_CONTRACT, WorkflowPlan, page_index_subject},
};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CatalogOutputRecord {
    pub deployment_id: String,
    pub source_job_id: String,
    pub output_index: u32,
    pub world_id: String,
    pub contract: ContractId,
    pub object: ObjectRef,
    pub emitted_records: u64,
    pub execution_id: String,
    pub trace_id: String,
    pub scope_visibility: String,
    pub tenant_id: Option<String>,
    pub created_at: chrono::DateTime<Utc>,
}

/// The capture record the upstream job wrote, from the outputs Vroster
/// committed for it in this deployment. An upstream job with no capture
/// (an imported document) yields `None`; more than one is ambiguous.
async fn upstream_capture(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    deployment_id: &str,
    upstream_job_id: &str,
) -> Result<Option<TypedObjectRef>> {
    let rows = sqlx::query(
        "SELECT object_store_id, object_bucket, object_key, object_digest_algo, \
                object_digest_hex, object_size_bytes, object_media_type \
         FROM vroster_output_catalog \
         WHERE deployment_id=$1 AND source_job_id=$2 AND contract=$3 \
         ORDER BY output_index LIMIT 2",
    )
    .bind(deployment_id)
    .bind(upstream_job_id)
    .bind(CAPTURE_CONTRACT)
    .fetch_all(&mut **tx)
    .await?;
    ensure!(
        rows.len() <= 1,
        "conflicting replay: upstream job `{upstream_job_id}` recorded more than one capture"
    );
    let Some(row) = rows.into_iter().next() else {
        return Ok(None);
    };
    Ok(Some(TypedObjectRef {
        contract: ContractId::declared(CAPTURE_CONTRACT)?,
        object: catalog_object(&row)?,
    }))
}

fn catalog_object(row: &sqlx::postgres::PgRow) -> Result<ObjectRef> {
    let digest_hex: String = row.try_get("object_digest_hex")?;
    let digest = match row.try_get::<String, _>("object_digest_algo")?.as_str() {
        "blake3" => ContentDigest::blake3(digest_hex)?,
        "sha256" => ContentDigest::sha256(digest_hex)?,
        other => anyhow::bail!("unsupported digest algorithm: {other}"),
    };
    let object_size: i64 = row.try_get("object_size_bytes")?;
    Ok(ObjectRef::immutable(
        row.try_get::<String, _>("object_store_id")?,
        row.try_get::<String, _>("object_bucket")?,
        row.try_get::<String, _>("object_key")?,
        digest,
        u64::try_from(object_size)?,
        row.try_get::<String, _>("object_media_type")?,
    )?)
}

#[derive(Clone)]
pub struct RosterStore {
    pool: PgPool,
}

impl RosterStore {
    pub async fn connect(url: &str) -> Result<Self> {
        let options = PgConnectOptions::from_str(url)
            .map_err(|_| anyhow::anyhow!("invalid PostgreSQL URL"))?;
        let pool = PgPoolOptions::new()
            .max_connections(8)
            .acquire_timeout(Duration::from_secs(10))
            .connect_with(options)
            .await
            .context("connect roster PostgreSQL")?;
        Ok(Self { pool })
    }

    pub async fn migrate(&self) -> Result<()> {
        sqlx::migrate!("./migrations").run(&self.pool).await?;
        Ok(())
    }

    pub async fn ping(&self) -> Result<()> {
        sqlx::query("SELECT 1").execute(&self.pool).await?;
        Ok(())
    }

    /// Persist a routed completion and every next job atomically. The result
    /// consumer may ACK only after this returns. Publication is a separate
    /// outbox relay, so broker outages do not lose the completed transition.
    pub async fn record_workflow_result(
        &self,
        result: &ResultEnvelope,
        pinned: &WorkflowPlan,
    ) -> Result<usize> {
        let mut dispatches = plan_result(result, pinned)?;
        let result_value = serde_json::to_value(result)?;
        let digest = blake3::hash(&serde_json::to_vec(result)?)
            .to_hex()
            .to_string();
        let mut tx = self.pool.begin().await?;
        sqlx::query(
            "INSERT INTO vroster_workflow_receipts (deployment_id, source_job_id, result_digest, result) \
             VALUES ($1, $2, $3, $4) ON CONFLICT DO NOTHING",
        )
        .bind(&pinned.deployment_id)
        .bind(&result.job_id)
        .bind(&digest)
        .bind(&result_value)
        .execute(&mut *tx)
        .await?;
        let stored: String = sqlx::query_scalar(
            "SELECT result_digest FROM vroster_workflow_receipts \
             WHERE deployment_id=$1 AND source_job_id=$2 FOR UPDATE",
        )
        .bind(&pinned.deployment_id)
        .bind(&result.job_id)
        .fetch_one(&mut *tx)
        .await?;
        ensure!(stored == digest, "conflicting replay for workflow result");
        for dispatch in &mut dispatches {
            let DispatchPayload::Index(request) = &mut dispatch.payload else {
                continue;
            };
            let Some(upstream) = &request.upstream else {
                continue;
            };
            request.capture =
                upstream_capture(&mut tx, &pinned.deployment_id, &upstream.job_id).await?;
            request.validate()?;
        }
        for dispatch in &dispatches {
            let envelope = serde_json::to_value(&dispatch.payload)?;
            sqlx::query(
                "INSERT INTO vroster_workflow_outbox \
                 (dispatch_id, deployment_id, source_job_id, route_id, output_index, subject, envelope) \
                 VALUES ($1, $2, $3, $4, $5, $6, $7) ON CONFLICT DO NOTHING",
            )
            .bind(&dispatch.dispatch_id)
            .bind(&pinned.deployment_id)
            .bind(&result.job_id)
            .bind(&dispatch.route_id)
            .bind(i32::try_from(dispatch.output_index)?)
            .bind(&dispatch.subject)
            .bind(&envelope)
            .execute(&mut *tx)
            .await?;
            let stored: (String, serde_json::Value) = sqlx::query_as(
                "SELECT subject, envelope FROM vroster_workflow_outbox WHERE dispatch_id=$1",
            )
            .bind(&dispatch.dispatch_id)
            .fetch_one(&mut *tx)
            .await?;
            ensure!(
                stored.0 == dispatch.subject && stored.1 == envelope,
                "conflicting replay for workflow dispatch"
            );
        }

        let (scope_vis, tenant_id) = match result.execution.as_ref().map(|e| &e.scope) {
            Some(DataScope::Private { tenant }) => ("tenant", Some(tenant.tenant_id().as_str())),
            _ => ("public", None),
        };
        for (index, output) in result.outputs.iter().enumerate() {
            let output_index = i32::try_from(index)?;
            let algo = match output.object.digest().algorithm() {
                DigestAlgorithm::Blake3 => "blake3",
                DigestAlgorithm::Sha256 => "sha256",
            };
            sqlx::query(
                "INSERT INTO vroster_output_catalog \
                 (deployment_id, source_job_id, output_index, world_id, contract, \
                  object_store_id, object_bucket, object_key, object_digest_algo, object_digest_hex, \
                  object_size_bytes, object_media_type, emitted_records, \
                  execution_id, trace_id, scope_visibility, tenant_id) \
                 VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17) \
                 ON CONFLICT (deployment_id, source_job_id, output_index) DO NOTHING",
            )
            .bind(&pinned.deployment_id)
            .bind(&result.job_id)
            .bind(output_index)
            .bind(&pinned.world_id)
            .bind(output.contract.as_str())
            .bind(output.object.store_id())
            .bind(output.object.bucket())
            .bind(output.object.object_key())
            .bind(algo)
            .bind(output.object.digest().hex())
            .bind(output.object.size_bytes() as i64)
            .bind(output.object.media_type())
            .bind(output.emitted_records as i64)
            .bind(&result.execution_id)
            .bind(&result.trace_id)
            .bind(scope_vis)
            .bind(tenant_id)
            .execute(&mut *tx)
            .await?;

            let stored_digest: String = sqlx::query_scalar(
                "SELECT object_digest_hex FROM vroster_output_catalog \
                 WHERE deployment_id=$1 AND source_job_id=$2 AND output_index=$3",
            )
            .bind(&pinned.deployment_id)
            .bind(&result.job_id)
            .bind(output_index)
            .fetch_one(&mut *tx)
            .await?;
            ensure!(
                stored_digest == output.object.digest().hex(),
                "conflicting replay for catalog output"
            );
        }

        tx.commit().await?;
        Ok(dispatches.len())
    }

    /// Replay-safe relay. A lost broker ACK can republish the same stable ID;
    /// target jobs remain idempotent by their deterministic job ID.
    pub async fn relay_workflow(
        &self,
        pinned: &WorkflowPlan,
        limit: u32,
        js: &async_nats::jetstream::Context,
    ) -> Result<usize> {
        ensure!((1..=100).contains(&limit), "invalid workflow relay limit");
        let mut sent = 0;
        for _ in 0..limit {
            let mut tx = self.pool.begin().await?;
            let row = sqlx::query(
                "SELECT dispatch_id, subject, envelope FROM vroster_workflow_outbox \
                 WHERE deployment_id=$1 AND published_at IS NULL \
                 ORDER BY created_at, dispatch_id FOR UPDATE SKIP LOCKED LIMIT 1",
            )
            .bind(&pinned.deployment_id)
            .fetch_optional(&mut *tx)
            .await?;
            let Some(row) = row else { break };
            let id: String = row.try_get("dispatch_id")?;
            let subject: String = row.try_get("subject")?;
            let envelope: serde_json::Value = row.try_get("envelope")?;
            ensure!(
                pinned.routes.iter().any(|route| {
                    if route.transform_id.is_some() {
                        subject == valle_core::workflow::admission_subject(&pinned.deployment_id)
                    } else {
                        route.to_subject == subject
                    }
                }) || (!pinned.page_index.is_empty()
                    && subject == page_index_subject(&pinned.deployment_id)),
                "pending workflow dispatch has an unpinned destination"
            );
            let payload = serde_json::to_vec(&envelope)?;
            ensure!(
                payload.len() <= 900_000,
                "workflow envelope exceeds broker limit"
            );
            let mut headers = async_nats::HeaderMap::new();
            headers.insert("Nats-Msg-Id", id.as_str());
            js.publish_with_headers(subject, headers, payload.into())
                .await?
                .await?;
            sqlx::query(
                "UPDATE vroster_workflow_outbox SET published_at=now() WHERE dispatch_id=$1",
            )
            .bind(&id)
            .execute(&mut *tx)
            .await?;
            tx.commit().await?;
            sent += 1;
        }
        Ok(sent)
    }

    pub async fn upsert(
        &self,
        namespace: &str,
        settings: &RosterSettings,
        input: &TargetInput,
    ) -> Result<Uuid> {
        input.validate()?;
        ensure!(
            settings.routes.contains_key(&input.route_id),
            "route_id is not configured"
        );
        let id: Uuid = sqlx::query_scalar(r#"
            INSERT INTO vroster_targets (id, namespace, route_id, target_key, payload, enabled, next_due_at, repeat_every_seconds)
            VALUES ($1, $2, $3, $4, $5, $6, $7, $8)
            ON CONFLICT (namespace, route_id, target_key) DO UPDATE SET
                payload = EXCLUDED.payload, enabled = EXCLUDED.enabled,
                next_due_at = EXCLUDED.next_due_at, repeat_every_seconds = EXCLUDED.repeat_every_seconds,
                updated_at = now()
            RETURNING id
        "#)
        .bind(Uuid::new_v4()).bind(namespace).bind(&input.route_id).bind(&input.target_key)
        .bind(&input.payload).bind(input.enabled).bind(input.next_due_at.unwrap_or_else(Utc::now))
        .bind(input.repeat_every_seconds).fetch_one(&self.pool).await?;
        Ok(id)
    }

    /// Claims at most one batch for a pinned route. Target state and the durable
    /// outbox commit together, so a crash cannot advance a cursor without a job.
    pub async fn claim_due(
        &self,
        namespace: &str,
        deployment_id: Uuid,
        route_id: &str,
        subject: &str,
        limit: u32,
    ) -> Result<usize> {
        let mut tx = self.pool.begin().await?;
        let rows = sqlx::query(
            r#"
            SELECT t.id, t.target_key, t.payload, t.generation, t.next_due_at
            FROM vroster_targets t
            WHERE t.namespace = $1 AND t.route_id = $2 AND t.enabled
              AND t.next_due_at <= now()
              AND NOT EXISTS (SELECT 1 FROM vroster_outbox o
                              WHERE o.target_id = t.id AND o.published_at IS NULL)
            ORDER BY t.next_due_at, t.id
            FOR UPDATE OF t SKIP LOCKED LIMIT $3
        "#,
        )
        .bind(namespace)
        .bind(route_id)
        .bind(limit as i64)
        .fetch_all(&mut *tx)
        .await?;
        for row in &rows {
            let target_id: Uuid = row.try_get("id")?;
            let generation: i64 = row.try_get::<i64, _>("generation")? + 1;
            let job = TargetJob {
                schema_version: 1,
                job_id: Uuid::new_v4(),
                deployment_id,
                target_id,
                generation,
                route_id: route_id.to_owned(),
                target_key: row.try_get("target_key")?,
                payload: row.try_get("payload")?,
                scheduled_at: row.try_get("next_due_at")?,
            };
            sqlx::query(
                r#"
                UPDATE vroster_targets SET generation = $2, last_enqueued_at = now(),
                    next_due_at = CASE WHEN repeat_every_seconds IS NULL THEN NULL
                        ELSE now() + repeat_every_seconds * interval '1 second' END,
                    updated_at = now() WHERE id = $1
            "#,
            )
            .bind(target_id)
            .bind(generation)
            .execute(&mut *tx)
            .await?;
            sqlx::query(r#"
                INSERT INTO vroster_outbox (job_id, target_id, generation, namespace, route_id, subject, envelope)
                VALUES ($1, $2, $3, $4, $5, $6, $7)
            "#).bind(job.job_id).bind(target_id).bind(generation).bind(namespace).bind(route_id)
                .bind(subject).bind(serde_json::to_value(&job)?).execute(&mut *tx).await?;
        }
        tx.commit().await?;
        Ok(rows.len())
    }

    /// Holds row locks until JetStream acknowledges persistence. A crash after
    /// ACK can replay the same job IDs; consumers must be idempotent by job_id.
    pub async fn relay_batch(
        &self,
        namespace: &str,
        route_id: &str,
        subject: &str,
        limit: u32,
        js: &async_nats::jetstream::Context,
    ) -> Result<usize> {
        let mut tx = self.pool.begin().await?;
        let rows = sqlx::query(
            r#"
            SELECT job_id, envelope, subject FROM vroster_outbox
            WHERE namespace = $1 AND route_id = $2 AND published_at IS NULL
            ORDER BY created_at, job_id FOR UPDATE SKIP LOCKED LIMIT $3
        "#,
        )
        .bind(namespace)
        .bind(route_id)
        .bind(limit as i64)
        .fetch_all(&mut *tx)
        .await?;
        if rows.is_empty() {
            return Ok(0);
        }
        let mut jobs = Vec::with_capacity(rows.len());
        let mut ids = Vec::with_capacity(rows.len());
        for row in &rows {
            ensure!(
                row.try_get::<String, _>("subject")? == subject,
                "pending outbox subject differs from active route"
            );
            let job: TargetJob = serde_json::from_value(row.try_get("envelope")?)?;
            ensure!(
                job.route_id == route_id,
                "pending job route differs from active route"
            );
            ids.push(job.job_id);
            jobs.push(job);
        }
        let batch = TargetBatch {
            schema_version: 1,
            namespace: namespace.to_owned(),
            route_id: route_id.to_owned(),
            jobs,
        };
        let payload = serde_json::to_vec(&batch)?;
        ensure!(
            payload.len() <= 900_000,
            "batch exceeds broker-safe payload limit"
        );
        let mut hash = blake3::Hasher::new();
        for id in &ids {
            hash.update(id.as_bytes());
        }
        let message_id = hash.finalize().to_hex().to_string();
        let mut headers = async_nats::HeaderMap::new();
        headers.insert("Nats-Msg-Id", message_id.as_str());
        js.publish_with_headers(subject.to_owned(), headers, payload.into())
            .await?
            .await?;
        sqlx::query("UPDATE vroster_outbox SET published_at = now() WHERE job_id = ANY($1)")
            .bind(&ids)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(rows.len())
    }

    pub async fn status(&self, namespace: &str) -> Result<serde_json::Value> {
        let due: i64 = sqlx::query_scalar("SELECT count(*) FROM vroster_targets WHERE namespace=$1 AND enabled AND next_due_at <= now()")
            .bind(namespace).fetch_one(&self.pool).await?;
        let pending: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM vroster_outbox WHERE namespace=$1 AND published_at IS NULL",
        )
        .bind(namespace)
        .fetch_one(&self.pool)
        .await?;
        let total: i64 =
            sqlx::query_scalar("SELECT count(*) FROM vroster_targets WHERE namespace=$1")
                .bind(namespace)
                .fetch_one(&self.pool)
                .await?;
        Ok(
            serde_json::json!({"namespace":namespace,"targets":total,"due":due,"pending_outbox":pending}),
        )
    }

    pub async fn workflow_status(&self, deployment_id: &str) -> Result<serde_json::Value> {
        let receipts: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM vroster_workflow_receipts WHERE deployment_id=$1",
        )
        .bind(deployment_id)
        .fetch_one(&self.pool)
        .await?;
        let pending: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM vroster_workflow_outbox \
             WHERE deployment_id=$1 AND published_at IS NULL",
        )
        .bind(deployment_id)
        .fetch_one(&self.pool)
        .await?;
        let published: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM vroster_workflow_outbox \
             WHERE deployment_id=$1 AND published_at IS NOT NULL",
        )
        .bind(deployment_id)
        .fetch_one(&self.pool)
        .await?;
        let catalog_outputs: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM vroster_output_catalog WHERE deployment_id=$1",
        )
        .bind(deployment_id)
        .fetch_one(&self.pool)
        .await?;
        Ok(serde_json::json!({
            "receipts": receipts,
            "pending": pending,
            "published": published,
            "catalog_outputs": catalog_outputs,
        }))
    }

    /// Authorization-filtered output catalog lookup: queries committed outputs
    /// matching the given contract and data scope. A private tenant scope only
    /// sees outputs emitted in that exact tenant's execution context.
    pub async fn lookup_outputs(
        &self,
        contract: &ContractId,
        scope: &DataScope,
        limit: u32,
    ) -> Result<Vec<CatalogOutputRecord>> {
        ensure!((1..=1000).contains(&limit), "limit must be 1..=1000");
        let (scope_vis, tenant_id) = match scope {
            DataScope::Private { tenant } => ("tenant", Some(tenant.tenant_id().as_str())),
            DataScope::Public => ("public", None),
        };
        let rows = if let Some(tenant) = tenant_id {
            sqlx::query(
                "SELECT deployment_id, source_job_id, output_index, world_id, contract, \
                        object_store_id, object_bucket, object_key, object_digest_algo, object_digest_hex, \
                        object_size_bytes, object_media_type, emitted_records, \
                        execution_id, trace_id, scope_visibility, tenant_id, created_at \
                 FROM vroster_output_catalog \
                 WHERE contract = $1 AND scope_visibility = $2 AND tenant_id = $3 \
                 ORDER BY created_at DESC, deployment_id, source_job_id, output_index \
                 LIMIT $4",
            )
            .bind(contract.as_str())
            .bind(scope_vis)
            .bind(tenant)
            .bind(limit as i64)
            .fetch_all(&self.pool)
            .await?
        } else {
            sqlx::query(
                "SELECT deployment_id, source_job_id, output_index, world_id, contract, \
                        object_store_id, object_bucket, object_key, object_digest_algo, object_digest_hex, \
                        object_size_bytes, object_media_type, emitted_records, \
                        execution_id, trace_id, scope_visibility, tenant_id, created_at \
                 FROM vroster_output_catalog \
                 WHERE contract = $1 AND scope_visibility = $2 \
                 ORDER BY created_at DESC, deployment_id, source_job_id, output_index \
                 LIMIT $3",
            )
            .bind(contract.as_str())
            .bind(scope_vis)
            .bind(limit as i64)
            .fetch_all(&self.pool)
            .await?
        };

        let mut records = Vec::with_capacity(rows.len());
        for row in rows {
            let object = catalog_object(&row)?;
            let contract_str: String = row.try_get("contract")?;
            let emitted_records: i64 = row.try_get("emitted_records")?;
            let output_index: i32 = row.try_get("output_index")?;
            records.push(CatalogOutputRecord {
                deployment_id: row.try_get("deployment_id")?,
                source_job_id: row.try_get("source_job_id")?,
                output_index: output_index as u32,
                world_id: row.try_get("world_id")?,
                contract: ContractId::declared(&contract_str)?,
                object,
                emitted_records: emitted_records as u64,
                execution_id: row.try_get("execution_id")?,
                trace_id: row.try_get("trace_id")?,
                scope_visibility: row.try_get("scope_visibility")?,
                tenant_id: row.try_get("tenant_id")?,
                created_at: row.try_get("created_at")?,
            });
        }
        Ok(records)
    }
}

/// Live proof against PostgreSQL and NATS JetStream:
/// `VROSTER_TEST_DATABASE_URL=<any database on the server> NATS_URL=<url>
///  cargo test -p vroster --lib page_index_outbox -- --ignored`.
/// It creates and drops its own database and uses a fresh deployment id.
#[cfg(test)]
mod page_index_outbox {
    use super::*;
    use crate::workflow::{PAGE_INDEX_ROUTE, fixtures};
    use valle_core::workflow::PageIndexRequest;

    struct Scratch {
        admin: PgPool,
        name: String,
        store: RosterStore,
    }

    async fn scratch() -> Scratch {
        let url = std::env::var("VROSTER_TEST_DATABASE_URL")
            .expect("VROSTER_TEST_DATABASE_URL names a database on the test server");
        let admin = PgPool::connect(&url).await.unwrap();
        let name = format!("vroster_test_{}", Uuid::new_v4().simple());
        sqlx::query(&format!("CREATE DATABASE {name}"))
            .execute(&admin)
            .await
            .unwrap();
        let options = PgConnectOptions::from_str(&url).unwrap().database(&name);
        let pool = PgPoolOptions::new()
            .max_connections(2)
            .connect_with(options)
            .await
            .unwrap();
        let store = RosterStore { pool };
        store.migrate().await.unwrap();
        Scratch { admin, name, store }
    }

    impl Scratch {
        async fn drop_database(self) {
            self.store.pool.close().await;
            sqlx::query(&format!("DROP DATABASE {} WITH (FORCE)", self.name))
                .execute(&self.admin)
                .await
                .unwrap();
        }

        async fn index_rows(&self, deployment_id: &str) -> Vec<(String, serde_json::Value)> {
            sqlx::query_as(
                "SELECT dispatch_id, envelope FROM vroster_workflow_outbox \
                 WHERE deployment_id=$1 AND route_id=$2 ORDER BY dispatch_id",
            )
            .bind(deployment_id)
            .bind(PAGE_INDEX_ROUTE)
            .fetch_all(&self.store.pool)
            .await
            .unwrap()
        }
    }

    #[tokio::test]
    #[ignore = "needs PostgreSQL (VROSTER_TEST_DATABASE_URL) and NATS_URL"]
    async fn page_index_outbox_records_once_and_survives_relay_retry() {
        use futures_util::FutureExt;

        let db = scratch().await;
        // A failed assertion must not leave the scratch database behind.
        let outcome = std::panic::AssertUnwindSafe(run(&db)).catch_unwind().await;
        db.drop_database().await;
        match outcome {
            Ok(result) => result.unwrap(),
            Err(panic) => std::panic::resume_unwind(panic),
        }
    }

    async fn run(db: &Scratch) -> Result<()> {
        use futures_util::FutureExt;

        let store = &db.store;
        let deployment_id = Uuid::new_v4().to_string();
        let plan = fixtures::plan(&deployment_id, true);

        // The fetch commits its capture; then the extraction completes twice.
        let fetch = fixtures::fetch(&plan);
        store.record_workflow_result(&fetch, &plan).await?;
        let extraction = fixtures::extraction(&plan, "extract-job");
        assert_eq!(store.record_workflow_result(&extraction, &plan).await?, 1);
        assert_eq!(store.record_workflow_result(&extraction, &plan).await?, 1);
        let rows = db.index_rows(&deployment_id).await;
        assert_eq!(rows.len(), 1, "replay must not add a second request");
        let (request_id, envelope) = &rows[0];
        let request: PageIndexRequest = serde_json::from_value(envelope.clone())?;
        request.validate()?;
        assert_eq!(&request.request_id, request_id);
        assert_eq!(request.artifact.object, extraction.outputs[0].object);
        assert_eq!(request.execution_id, extraction.execution_id);
        // The exact capture the upstream fetch wrote, found through the trail.
        let capture = request.capture.as_ref().expect("upstream capture");
        assert_eq!(capture.object, fetch.outputs[0].object);
        assert_eq!(request.upstream.as_ref().unwrap().job_id, fetch.job_id);

        // Opted out: the same completions queue no request.
        let quiet_id = Uuid::new_v4().to_string();
        let quiet = fixtures::plan(&quiet_id, false);
        store
            .record_workflow_result(&fixtures::fetch(&quiet), &quiet)
            .await?;
        assert_eq!(
            store
                .record_workflow_result(&fixtures::extraction(&quiet, "extract-job"), &quiet)
                .await?,
            0
        );
        assert!(db.index_rows(&quiet_id).await.is_empty());

        // Keep the fixture's Vextract job out of the shared runs stream.
        sqlx::query(
            "UPDATE vroster_workflow_outbox SET published_at=now() \
             WHERE deployment_id=$1 AND route_id<>$2",
        )
        .bind(&deployment_id)
        .bind(PAGE_INDEX_ROUTE)
        .execute(&store.pool)
        .await?;

        let nats = std::env::var("NATS_URL").expect("NATS_URL");
        let js = async_nats::jetstream::new(async_nats::connect(nats).await?);
        let subject = page_index_subject(&deployment_id);
        let (stream_name, temporary) = match js.stream_by_subject(subject.clone()).await {
            Ok(name) => (name, false),
            Err(_) => {
                let name = format!("VROSTER_PAGE_INDEX_TEST_{}", Uuid::new_v4().simple());
                js.create_stream(async_nats::jetstream::stream::Config {
                    name: name.clone(),
                    subjects: vec![subject.clone()],
                    ..Default::default()
                })
                .await?;
                (name, true)
            }
        };
        let outcome = std::panic::AssertUnwindSafe(async {
            let stream = js.get_stream(&stream_name).await?;
            assert_eq!(store.relay_workflow(&plan, 10, &js).await?, 1);
            let first = stream.get_last_raw_message_by_subject(&subject).await?;

            // A relay that published but lost its commit sees the row again.
            sqlx::query(
                "UPDATE vroster_workflow_outbox SET published_at=NULL WHERE dispatch_id=$1",
            )
            .bind(request_id)
            .execute(&store.pool)
            .await?;
            assert_eq!(store.relay_workflow(&plan, 10, &js).await?, 1);
            let second = stream.get_last_raw_message_by_subject(&subject).await?;
            assert_eq!(second.sequence, first.sequence, "broker dedupes the retry");
            assert_eq!(
                serde_json::from_slice::<serde_json::Value>(&second.payload)?,
                *envelope
            );
            assert_eq!(
                second
                    .headers
                    .get(async_nats::header::NATS_MESSAGE_ID)
                    .map(|value| value.as_str()),
                Some(request_id.as_str())
            );
            assert_eq!(store.relay_workflow(&plan, 10, &js).await?, 0);
            anyhow::Ok(())
        })
        .catch_unwind()
        .await;
        if temporary {
            js.delete_stream(&stream_name).await?;
        }
        match outcome {
            Ok(result) => result,
            Err(panic) => std::panic::resume_unwind(panic),
        }
    }
}
