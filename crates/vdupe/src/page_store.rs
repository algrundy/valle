//! PostgreSQL page ledger + outbox. Same atomic claim/outbox pattern as the
//! Solana path, in separate tables so neither path can affect the other.
use crate::{
    page::{LoadedPageAuthority, PageAuthority, PreparedPage},
    postgres::{Admission, FetchStore},
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use sqlx::Row;
use vcapture::{
    capture::{CaptureReceipt, FetchFailure},
    page::PageWork,
};

#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct PageStatus {
    pub key: String,
    pub capture_id: String,
    pub job_id: String,
    pub generation: i64,
    pub published: bool,
    pub completed: bool,
    pub failed: bool,
    pub receipt: Option<CaptureReceipt>,
    pub failure: Option<FetchFailure>,
}

#[derive(Debug, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct PageSummary {
    pub admitted: i64,
    pub published: i64,
    pub completed: i64,
    pub failed: i64,
}

impl FetchStore {
    pub async fn admit_pages(
        &self,
        authority: &LoadedPageAuthority,
        payload: &[u8],
        signature: Option<&str>,
    ) -> Result<Admission> {
        let prepared = authority.prepare(payload, signature)?;
        self.admit_prepared_pages(&prepared).await
    }

    pub(crate) async fn admit_prepared_pages(
        &self,
        prepared: &[PreparedPage],
    ) -> Result<Admission> {
        // One statement: claim and outbox row commit together or not at all.
        // Sorting keeps overlapping concurrent submissions deadlock-free.
        let count = sqlx::query_scalar::<_, i64>(
            r#"
            WITH candidates AS (
                SELECT * FROM jsonb_to_recordset($1::jsonb)
                AS x(key text, capture_id text, namespace text, producer_id text,
                     observation_key text, job jsonb, work_subject text, work jsonb)
            ), inserted AS (
                INSERT INTO vdupe_page_fetches(fetch_key, namespace, capture_id, producer_id,
                    observation_key, job, job_id)
                SELECT DISTINCT ON (key) key, namespace, capture_id, producer_id, observation_key,
                    job, work->>'job_id'
                FROM candidates ORDER BY key ON CONFLICT (fetch_key) DO NOTHING
                RETURNING fetch_key, job_id
            ), queued AS (
                INSERT INTO vdupe_page_outbox(fetch_key, job_id, subject, envelope)
                SELECT i.fetch_key, i.job_id, c.work_subject, c.work
                FROM inserted i JOIN LATERAL (
                    SELECT work_subject, work FROM candidates WHERE key = i.fetch_key LIMIT 1
                ) c ON true
                RETURNING fetch_key
            ) SELECT count(*) FROM queued
        "#,
        )
        .bind(serde_json::to_value(prepared)?)
        .fetch_one(self.pool())
        .await?;
        Ok(Admission {
            inserted: count as u64,
            duplicates: prepared.len() as u64 - count as u64,
        })
    }

    /// Publishes up to `limit` pending page jobs while holding their outbox
    /// row locks. All publishes are in flight together; only rows whose
    /// JetStream persistence ACK arrived are marked published, in the same
    /// transaction. Returns how many were published; any broker failure is
    /// returned after the successful subset is committed.
    pub async fn relay_page_batch(
        &self,
        authority: &PageAuthority,
        js: &async_nats::jetstream::Context,
        limit: i64,
    ) -> Result<usize> {
        let mut tx = self.pool().begin().await?;
        let rows = sqlx::query(
            r#"
            SELECT o.fetch_key, o.job_id, o.subject, o.envelope
            FROM vdupe_page_outbox o JOIN vdupe_page_fetches f USING(fetch_key)
            WHERE o.published_at IS NULL AND f.namespace = $1 AND o.subject = $2
            ORDER BY o.created_at, o.fetch_key FOR UPDATE OF o SKIP LOCKED LIMIT $3
        "#,
        )
        .bind(&authority.namespace)
        .bind(&authority.work_subject)
        .bind(limit)
        .fetch_all(&mut *tx)
        .await?;
        if rows.is_empty() {
            return Ok(0);
        }
        let mut pending = Vec::with_capacity(rows.len());
        for row in &rows {
            let envelope: serde_json::Value = row.try_get("envelope")?;
            let work: PageWork = serde_json::from_value(envelope.clone())?;
            work.validate()?;
            let job_id: String = row.try_get("job_id")?;
            ensure!(
                work.namespace == authority.namespace && work.job_id == job_id,
                "pending page outbox row does not match its envelope"
            );
            let mut headers = async_nats::HeaderMap::new();
            headers.insert("Nats-Msg-Id", job_id.as_str());
            let publish = js
                .publish_with_headers(
                    row.try_get::<String, _>("subject")?,
                    headers,
                    serde_json::to_vec(&envelope)?.into(),
                )
                .await;
            pending.push((row.try_get::<String, _>("fetch_key")?, publish));
        }
        let mut published = Vec::with_capacity(pending.len());
        let mut failure = None;
        for (fetch_key, publish) in pending {
            match publish {
                Ok(ack) => match ack.await {
                    Ok(_) => published.push(fetch_key),
                    Err(error) => failure = Some(anyhow::Error::from(error)),
                },
                Err(error) => failure = Some(anyhow::Error::from(error)),
            }
        }
        sqlx::query("UPDATE vdupe_page_outbox SET published_at = now() WHERE fetch_key = ANY($1)")
            .bind(&published)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        match failure {
            Some(error) => Err(error.context(format!(
                "{} of {} page jobs published",
                published.len(),
                rows.len()
            ))),
            None => Ok(published.len()),
        }
    }

    /// Completion requires vnet's durable receipt for this fetch's capture ID.
    /// Any generation's receipt completes it: the capture ID is per observation,
    /// so it is the same logical capture regardless of which attempt produced it.
    pub async fn complete_page(
        &self,
        authority: &PageAuthority,
        receipt: &CaptureReceipt,
    ) -> Result<bool> {
        receipt.validate()?;
        ensure!(
            receipt.namespace == authority.namespace,
            "receipt outside page authority"
        );
        let changed = sqlx::query(
            r#"
            UPDATE vdupe_page_fetches SET completed_at = now(), receipt = $1
            WHERE fetch_key = $2 AND capture_id = $3 AND namespace = $4 AND completed_at IS NULL
        "#,
        )
        .bind(serde_json::to_value(receipt)?)
        .bind(&receipt.fetch_key)
        .bind(&receipt.capture_id)
        .bind(&authority.namespace)
        .execute(self.pool())
        .await?
        .rows_affected();
        Ok(changed > 0)
    }

    /// Terminal failure from vproxy. Fenced to the current generation so a
    /// late failure from a superseded job cannot mark a retried fetch failed.
    pub async fn fail_page(
        &self,
        authority: &PageAuthority,
        failure: &FetchFailure,
    ) -> Result<bool> {
        failure.validate()?;
        let changed = sqlx::query(
            r#"
            UPDATE vdupe_page_fetches SET failed_at = now(), failure = $1
            WHERE fetch_key = $2 AND job_id = $3 AND namespace = $4
              AND completed_at IS NULL AND failed_at IS NULL
        "#,
        )
        .bind(serde_json::to_value(failure)?)
        .bind(&failure.fetch_key)
        .bind(&failure.job_id)
        .bind(&authority.namespace)
        .execute(self.pool())
        .await?
        .rows_affected();
        Ok(changed > 0)
    }

    pub async fn page_status(&self, key: &str) -> Result<Option<PageStatus>> {
        let row = sqlx::query(
            r#"
            SELECT f.fetch_key, f.capture_id, f.job_id, f.generation, f.receipt, f.failure,
                f.completed_at IS NOT NULL AS completed, f.failed_at IS NOT NULL AS failed,
                o.published_at IS NOT NULL AS published
            FROM vdupe_page_fetches f JOIN vdupe_page_outbox o USING(fetch_key)
            WHERE f.fetch_key = $1
        "#,
        )
        .bind(key)
        .fetch_optional(self.pool())
        .await?;
        row.map(|r| {
            Ok(PageStatus {
                key: r.try_get("fetch_key")?,
                capture_id: r.try_get("capture_id")?,
                job_id: r.try_get("job_id")?,
                generation: r.try_get("generation")?,
                published: r.try_get("published")?,
                completed: r.try_get("completed")?,
                failed: r.try_get("failed")?,
                receipt: r
                    .try_get::<Option<serde_json::Value>, _>("receipt")?
                    .map(serde_json::from_value)
                    .transpose()?,
                failure: r
                    .try_get::<Option<serde_json::Value>, _>("failure")?
                    .map(serde_json::from_value)
                    .transpose()?,
            })
        })
        .transpose()
    }

    pub async fn page_summary(&self, namespace: &str) -> Result<PageSummary> {
        let row = sqlx::query(
            r#"
            SELECT count(*) AS admitted,
                count(*) FILTER (WHERE o.published_at IS NOT NULL) AS published,
                count(*) FILTER (WHERE f.completed_at IS NOT NULL) AS completed,
                count(*) FILTER (WHERE f.failed_at IS NOT NULL AND f.completed_at IS NULL) AS failed
            FROM vdupe_page_fetches f JOIN vdupe_page_outbox o USING(fetch_key)
            WHERE f.namespace = $1
        "#,
        )
        .bind(namespace)
        .fetch_one(self.pool())
        .await?;
        Ok(PageSummary {
            admitted: row.try_get("admitted")?,
            published: row.try_get("published")?,
            completed: row.try_get("completed")?,
            failed: row.try_get("failed")?,
        })
    }

    /// Operator recovery after a terminal failure or lost job. Keeps the claim
    /// and capture ID, advances the generation (new job/message ID) and clears
    /// the failure. Completed fetches cannot be retried; a later observation
    /// window is the way to capture the page again.
    pub async fn retry_page(&self, authority: &PageAuthority, key: &str) -> Result<String> {
        let mut tx = self.pool().begin().await?;
        let row = sqlx::query(
            "SELECT generation, completed_at IS NOT NULL AS completed FROM vdupe_page_fetches \
             WHERE fetch_key = $1 AND namespace = $2 FOR UPDATE",
        )
        .bind(key)
        .bind(&authority.namespace)
        .fetch_optional(&mut *tx)
        .await?
        .context("unknown page fetch key")?;
        ensure!(
            !row.try_get::<bool, _>("completed")?,
            "completed page fetch cannot be retried; submit a new observation window instead"
        );
        let envelope: serde_json::Value =
            sqlx::query_scalar("SELECT envelope FROM vdupe_page_outbox WHERE fetch_key = $1")
                .bind(key)
                .fetch_one(&mut *tx)
                .await?;
        let mut work: PageWork = serde_json::from_value(envelope)?;
        let generation = row
            .try_get::<i64, _>("generation")?
            .checked_add(1)
            .context("generation overflow")?;
        work.generation = generation;
        work.job_id = PageWork::job_id_for(key, generation);
        work.validate()?;
        let value = serde_json::to_value(&work)?;
        sqlx::query(
            "UPDATE vdupe_page_fetches SET generation = $2, job_id = $3, failed_at = NULL, \
             failure = NULL WHERE fetch_key = $1",
        )
        .bind(key)
        .bind(generation)
        .bind(&work.job_id)
        .execute(&mut *tx)
        .await?;
        sqlx::query(
            "UPDATE vdupe_page_outbox SET job_id = $2, envelope = $3, subject = $4, \
             published_at = NULL, created_at = now() WHERE fetch_key = $1",
        )
        .bind(key)
        .bind(&work.job_id)
        .bind(value)
        .bind(&authority.work_subject)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(work.job_id)
    }
}
