//! PostgreSQL is the authority; NATS's finite duplicate window is only an optimization.
use crate::fetch::{Authority, FetchBatch, PreparedFetch};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use sqlx::{PgPool, Row, postgres::PgPoolOptions};
use valle_core::transport::{ResultEnvelope, WorkEnvelope};

#[derive(Clone)]
pub struct FetchStore {
    pool: PgPool,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct Admission {
    pub inserted: u64,
    pub duplicates: u64,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct FetchStatus {
    pub key: String,
    pub job_id: String,
    pub generation: i64,
    pub published: bool,
    pub completed: bool,
}

impl FetchStore {
    pub async fn connect(database_url: &str) -> Result<Self> {
        let pool = PgPoolOptions::new()
            .max_connections(8)
            .acquire_timeout(std::time::Duration::from_secs(10))
            .connect(database_url)
            .await
            .context("connect vdupe PostgreSQL")?;
        Ok(Self { pool })
    }
    pub fn from_pool(pool: PgPool) -> Self {
        Self { pool }
    }
    pub(crate) fn pool(&self) -> &PgPool {
        &self.pool
    }
    pub async fn migrate(&self) -> Result<()> {
        sqlx::migrate!("./migrations").run(&self.pool).await?;
        Ok(())
    }

    pub async fn admit(&self, authority: &Authority, batch: &FetchBatch) -> Result<Admission> {
        let prepared = batch.prepare(authority)?;
        self.admit_prepared(&prepared).await
    }

    pub(crate) async fn admit_prepared(&self, prepared: &[PreparedFetch]) -> Result<Admission> {
        // One statement = atomic ledger + outbox insertion. SORT before inserting
        // keeps overlapping concurrent batches from locking keys in opposite order.
        let count = sqlx::query_scalar::<_, i64>(
            r#"
            WITH candidates AS (
                SELECT * FROM jsonb_to_recordset($1::jsonb)
                AS x(key text, namespace text, request jsonb, work_subject text, work jsonb)
            ), inserted AS (
                INSERT INTO vdupe_fetches(fetch_key, namespace, request, work_subject, work, job_id)
                SELECT key, namespace, request, work_subject, work, work->'job'->>'id'
                FROM candidates ORDER BY key ON CONFLICT (fetch_key) DO NOTHING
                RETURNING fetch_key, work_subject, work, job_id
            ), queued AS (
                INSERT INTO vdupe_outbox(fetch_key, subject, envelope, job_id)
                SELECT fetch_key, work_subject, work, job_id FROM inserted RETURNING fetch_key
            ) SELECT count(*) FROM queued
        "#,
        )
        .bind(serde_json::to_value(prepared)?)
        .fetch_one(&self.pool)
        .await?;
        Ok(Admission {
            inserted: count as u64,
            duplicates: prepared.len() as u64 - count as u64,
        })
    }

    /// Holds the outbox row lock through the broker's durable publish ACK.
    /// A crash after broker ACK but before commit may deliver again, always with
    /// the same job/idempotency key. Never mark an unacknowledged publish sent.
    pub async fn relay_one(
        &self,
        authority: &Authority,
        js: &async_nats::jetstream::Context,
    ) -> Result<bool> {
        let mut tx = self.pool.begin().await?;
        let row = sqlx::query(
            r#"
            SELECT o.fetch_key, o.job_id, o.subject, o.envelope
            FROM vdupe_outbox o JOIN vdupe_fetches f USING(fetch_key)
            WHERE o.published_at IS NULL AND f.namespace = $1 AND o.subject = $2
            ORDER BY o.created_at, o.fetch_key FOR UPDATE OF o SKIP LOCKED LIMIT 1
        "#,
        )
        .bind(&authority.namespace)
        .bind(&authority.work_subject)
        .fetch_optional(&mut *tx)
        .await?;
        let Some(row) = row else { return Ok(false) };
        let envelope: serde_json::Value = row.try_get("envelope")?;
        let work: WorkEnvelope = serde_json::from_value(envelope.clone())?;
        // A deployment must not accidentally flush another pinned route's queue.
        ensure!(
            work.system_id == authority.system_id
                && work.tram_id == authority.tram_id
                && work.job.binding_id == authority.binding_id
                && work.job.descriptor_ref.as_ref() == Some(&authority.descriptor_ref)
                && work.job.execution.scope == authority.scope,
            "pending outbox authority mismatch"
        );
        let job_id: String = row.try_get("job_id")?;
        let mut headers = async_nats::HeaderMap::new();
        headers.insert("Nats-Msg-Id", job_id.as_str());
        js.publish_with_headers(
            row.try_get::<String, _>("subject")?,
            headers,
            serde_json::to_vec(&envelope)?.into(),
        )
        .await?
        .await?;
        sqlx::query("UPDATE vdupe_outbox SET published_at = now() WHERE fetch_key = $1")
            .bind(row.try_get::<String, _>("fetch_key")?)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(true)
    }

    /// Complete only current-generation jobs with durable outputs. Null/RPC
    /// failures must remain retries, never be represented as successful results.
    pub async fn complete(&self, authority: &Authority, result: &ResultEnvelope) -> Result<bool> {
        ensure!(result.schema_version == 1, "unsupported result schema");
        ensure!(
            result.system_id == authority.system_id
                && result.tram_id == authority.tram_id
                && result.binding_id == authority.binding_id,
            "result outside authority"
        );
        ensure!(
            !result.outputs.is_empty()
                && result
                    .outputs
                    .iter()
                    .all(|o| o.contract == authority.output_contract),
            "completion requires durable outputs with the pinned contract"
        );
        let changed = sqlx::query(
            r#"
            UPDATE vdupe_fetches SET completed_at = now(), result = $1
            WHERE job_id = $2 AND namespace = $3 AND completed_at IS NULL
              AND work->>'system_id' = $4 AND work->>'tram_id' = $5
              AND work->'job'->>'binding_id' = $6
              AND work->'job'->'execution'->>'execution_id' = $7
              AND work->'job'->'execution'->>'trace_id' = $8
              AND work->'job'->'descriptor_ref' = $9
              AND work->'job'->'execution'->'scope' = $10
        "#,
        )
        .bind(serde_json::to_value(result)?)
        .bind(&result.job_id)
        .bind(&authority.namespace)
        .bind(&authority.system_id)
        .bind(&authority.tram_id)
        .bind(&authority.binding_id)
        .bind(&result.execution_id)
        .bind(&result.trace_id)
        .bind(serde_json::to_value(&authority.descriptor_ref)?)
        .bind(serde_json::to_value(&authority.scope)?)
        .execute(&self.pool)
        .await?
        .rows_affected();
        // Zero includes redelivered, unknown and superseded results; none can
        // resurrect or complete a newer attempt. The adapter logs this outcome.
        Ok(changed > 0)
    }

    pub async fn status(&self, key: &str) -> Result<Option<FetchStatus>> {
        let row = sqlx::query(
            r#"
            SELECT f.fetch_key, f.job_id, f.generation, f.completed_at IS NOT NULL AS completed,
                o.published_at IS NOT NULL AS published
            FROM vdupe_fetches f JOIN vdupe_outbox o USING(fetch_key) WHERE f.fetch_key = $1
        "#,
        )
        .bind(key)
        .fetch_optional(&self.pool)
        .await?;
        row.map(|r| {
            Ok(FetchStatus {
                key: r.try_get("fetch_key")?,
                job_id: r.try_get("job_id")?,
                generation: r.try_get("generation")?,
                published: r.try_get("published")?,
                completed: r.try_get("completed")?,
            })
        })
        .transpose()
    }

    /// Explicit operator recovery for terminally failed/lost jobs. Never delete
    /// the claim; generation yields a fresh broker ID and fences late results.
    /// Stop the old worker job before calling: this is not automatic lease expiry.
    pub async fn retry(&self, authority: &Authority, key: &str) -> Result<String> {
        let mut tx = self.pool.begin().await?;
        let row = sqlx::query("SELECT work, request, generation, completed_at IS NOT NULL AS completed FROM vdupe_fetches WHERE fetch_key = $1 AND namespace = $2 FOR UPDATE")
            .bind(key).bind(&authority.namespace).fetch_optional(&mut *tx).await?.context("unknown fetch key")?;
        ensure!(
            !row.try_get::<bool, _>("completed")?,
            "completed fetch cannot be retried; use a new dataset revision for intentional refresh"
        );
        let mut work: WorkEnvelope = serde_json::from_value(row.try_get("work")?)?;
        let request = serde_json::from_value(row.try_get("request")?)?;
        let prepared = authority.prepare(&crate::fetch::FetchCandidate {
            request,
            work: work.clone(),
        })?;
        ensure!(
            prepared.key == key,
            "fetch key does not belong to this authority revision"
        );
        let generation = row
            .try_get::<i64, _>("generation")?
            .checked_add(1)
            .context("generation overflow")?;
        work.job.id = format!("fetch-{key}-{generation}");
        work.job.idempotency_key = work.job.id.clone();
        work.job.attempt = 0;
        let value = serde_json::to_value(&work)?;
        sqlx::query("UPDATE vdupe_fetches SET generation = $2, job_id = $3, work = $4, work_subject = $5 WHERE fetch_key = $1")
            .bind(key).bind(generation).bind(&work.job.id).bind(&value).bind(&authority.work_subject).execute(&mut *tx).await?;
        sqlx::query("UPDATE vdupe_outbox SET job_id = $2, envelope = $3, subject = $4, published_at = NULL, created_at = now() WHERE fetch_key = $1")
            .bind(key).bind(&work.job.id).bind(value).bind(&authority.work_subject).execute(&mut *tx).await?;
        tx.commit().await?;
        Ok(work.job.id)
    }
}
