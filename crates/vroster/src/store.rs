use std::{str::FromStr, time::Duration};

use anyhow::{Context, Result, ensure};
use chrono::Utc;
use sqlx::{
    PgPool, Row,
    postgres::{PgConnectOptions, PgPoolOptions},
};
use uuid::Uuid;

use crate::{
    config::RosterSettings,
    model::{TargetBatch, TargetInput, TargetJob},
};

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
}
