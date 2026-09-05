//! Persistence for registered component releases.
//!
//! `ReleaseStore` is a small trait rather than a concrete `SqliteStore`
//! reference throughout the handler code, because the SQLite-backed
//! implementation here is meant to get a real registry running with zero
//! extra infrastructure — not to be the permanent answer. When this moves
//! to Postgres (or anywhere else), only a new impl of this trait and the
//! wiring in `main.rs` need to change; `routes.rs` doesn't.
//!
//! The same table also *is* the idempotency store: rows are keyed by the
//! content-addressed descriptor digest, so "already registered" and
//! "duplicate submission" are the same lookup.

use std::str::FromStr;

use async_trait::async_trait;
use sqlx::{
    Row,
    sqlite::{SqliteConnectOptions, SqlitePool, SqlitePoolOptions},
};

#[derive(Debug, Clone)]
pub struct StoredRelease {
    pub digest_hex: String,
    pub component_id: String,
    pub version: String,
    pub signing_key_id: String,
    pub publisher_id: String,
    pub release_json: Vec<u8>,
    pub received_at_unix: i64,
}

pub struct NewRelease<'a> {
    pub digest_hex: &'a str,
    pub component_id: &'a str,
    pub version: &'a str,
    pub signing_key_id: &'a str,
    pub publisher_id: &'a str,
    pub release_json: &'a [u8],
}

#[async_trait]
pub trait ReleaseStore: Send + Sync {
    async fn get_by_digest(&self, digest_hex: &str) -> anyhow::Result<Option<StoredRelease>>;

    /// Inserts a new row. Callers are expected to have already checked
    /// `get_by_digest` for idempotency; this returns an error if the digest
    /// somehow already exists (defense in depth against a race between the
    /// check and the insert, not the primary idempotency path).
    async fn insert(&self, record: NewRelease<'_>) -> anyhow::Result<()>;
}

pub struct SqliteStore {
    pool: SqlitePool,
}

impl SqliteStore {
    pub async fn connect(database_url: &str) -> anyhow::Result<Self> {
        // Plain `.connect(url)` fails if the file doesn't exist yet, which
        // is a well-known sqlx surprise on a fresh deploy — connect via
        // options with `create_if_missing` instead so first-run "just works".
        let options = SqliteConnectOptions::from_str(database_url)
            .map_err(|error| anyhow::anyhow!("invalid database_url {database_url}: {error}"))?
            .create_if_missing(true);
        let pool = SqlitePoolOptions::new()
            .max_connections(8)
            .connect_with(options)
            .await
            .map_err(|error| anyhow::anyhow!("failed to open {database_url}: {error}"))?;
        sqlx::migrate!("./migrations")
            .run(&pool)
            .await
            .map_err(|error| anyhow::anyhow!("failed to run migrations: {error}"))?;
        Ok(Self { pool })
    }
}

#[async_trait]
impl ReleaseStore for SqliteStore {
    async fn get_by_digest(&self, digest_hex: &str) -> anyhow::Result<Option<StoredRelease>> {
        let row = sqlx::query(
            "SELECT digest_hex, component_id, version, signing_key_id, publisher_id, \
             release_json, received_at_unix FROM component_releases WHERE digest_hex = ?1",
        )
        .bind(digest_hex)
        .fetch_optional(&self.pool)
        .await?;

        Ok(match row {
            Some(row) => Some(StoredRelease {
                digest_hex: row.try_get("digest_hex")?,
                component_id: row.try_get("component_id")?,
                version: row.try_get("version")?,
                signing_key_id: row.try_get("signing_key_id")?,
                publisher_id: row.try_get("publisher_id")?,
                release_json: row.try_get("release_json")?,
                received_at_unix: row.try_get("received_at_unix")?,
            }),
            None => None,
        })
    }

    async fn insert(&self, record: NewRelease<'_>) -> anyhow::Result<()> {
        let received_at_unix = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_secs() as i64)
            .unwrap_or(0);

        sqlx::query(
            "INSERT INTO component_releases \
             (digest_hex, component_id, version, signing_key_id, publisher_id, release_json, received_at_unix) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        )
        .bind(record.digest_hex)
        .bind(record.component_id)
        .bind(record.version)
        .bind(record.signing_key_id)
        .bind(record.publisher_id)
        .bind(record.release_json)
        .bind(received_at_unix)
        .execute(&self.pool)
        .await
        .map_err(|error| anyhow::anyhow!("failed to insert component release: {error}"))?;
        Ok(())
    }
}
