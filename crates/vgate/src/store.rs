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
    pub catalog_ref: String,
    pub display_name: String,
    pub component_kind: String,
    pub execution_mode: String,
    pub signing_key_id: String,
    pub publisher_id: String,
    pub status: String,
    pub channel: String,
    pub visibility: String,
    pub release_json: Vec<u8>,
    pub received_at_unix: i64,
    pub activated_at_unix: Option<i64>,
    pub deprecated_at_unix: Option<i64>,
    pub revoked_at_unix: Option<i64>,
    pub updated_at_unix: i64,
    pub is_current: bool,
}

pub struct NewRelease<'a> {
    pub digest_hex: &'a str,
    pub component_id: &'a str,
    pub version: &'a str,
    pub catalog_ref: &'a str,
    pub display_name: &'a str,
    pub component_kind: &'a str,
    pub execution_mode: &'a str,
    pub signing_key_id: &'a str,
    pub publisher_id: &'a str,
    pub release_json: &'a [u8],
}

#[async_trait]
pub trait ReleaseStore: Send + Sync {
    async fn get_by_digest(&self, digest_hex: &str) -> anyhow::Result<Option<StoredRelease>>;

    /// Returns the release explicitly selected for each component. Historical
    /// versions remain in the registry but are not sent in the component map.
    async fn get_current_releases(&self) -> anyhow::Result<Vec<StoredRelease>>;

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
            "SELECT digest_hex, component_id, version, catalog_ref, display_name, component_kind, execution_mode, \
             signing_key_id, publisher_id, status, channel, visibility, release_json, \
             received_at_unix, activated_at_unix, deprecated_at_unix, revoked_at_unix, \
             updated_at_unix, is_current \
             FROM component_releases WHERE digest_hex = ?1",
        )
        .bind(digest_hex)
        .fetch_optional(&self.pool)
        .await?;

        Ok(match row {
            Some(row) => Some(StoredRelease {
                digest_hex: row.try_get("digest_hex")?,
                component_id: row.try_get("component_id")?,
                version: row.try_get("version")?,
                catalog_ref: row.try_get("catalog_ref")?,
                display_name: row.try_get("display_name")?,
                component_kind: row.try_get("component_kind")?,
                execution_mode: row.try_get("execution_mode")?,
                signing_key_id: row.try_get("signing_key_id")?,
                publisher_id: row.try_get("publisher_id")?,
                status: row.try_get("status")?,
                channel: row.try_get("channel")?,
                visibility: row.try_get("visibility")?,
                release_json: row.try_get("release_json")?,
                received_at_unix: row.try_get("received_at_unix")?,
                activated_at_unix: row.try_get("activated_at_unix")?,
                deprecated_at_unix: row.try_get("deprecated_at_unix")?,
                revoked_at_unix: row.try_get("revoked_at_unix")?,
                updated_at_unix: row.try_get("updated_at_unix")?,
                is_current: row.try_get("is_current")?,
            }),
            None => None,
        })
    }

    async fn get_current_releases(&self) -> anyhow::Result<Vec<StoredRelease>> {
        let rows = sqlx::query(
            "SELECT digest_hex, component_id, version, catalog_ref, display_name, component_kind, execution_mode, \
             signing_key_id, publisher_id, status, channel, visibility, release_json, \
             received_at_unix, activated_at_unix, deprecated_at_unix, revoked_at_unix, \
             updated_at_unix, is_current FROM component_releases \
             WHERE is_current = 1 AND status = 'active' ORDER BY component_id",
        )
        .fetch_all(&self.pool)
        .await?;

        rows.into_iter()
            .map(|row| {
                Ok(StoredRelease {
                    digest_hex: row.try_get("digest_hex")?,
                    component_id: row.try_get("component_id")?,
                    version: row.try_get("version")?,
                    catalog_ref: row.try_get("catalog_ref")?,
                    display_name: row.try_get("display_name")?,
                    component_kind: row.try_get("component_kind")?,
                    execution_mode: row.try_get("execution_mode")?,
                    signing_key_id: row.try_get("signing_key_id")?,
                    publisher_id: row.try_get("publisher_id")?,
                    status: row.try_get("status")?,
                    channel: row.try_get("channel")?,
                    visibility: row.try_get("visibility")?,
                    release_json: row.try_get("release_json")?,
                    received_at_unix: row.try_get("received_at_unix")?,
                    activated_at_unix: row.try_get("activated_at_unix")?,
                    deprecated_at_unix: row.try_get("deprecated_at_unix")?,
                    revoked_at_unix: row.try_get("revoked_at_unix")?,
                    updated_at_unix: row.try_get("updated_at_unix")?,
                    is_current: row.try_get("is_current")?,
                })
            })
            .collect()
    }

    async fn insert(&self, record: NewRelease<'_>) -> anyhow::Result<()> {
        let received_at_unix = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_secs() as i64)
            .unwrap_or(0);

        let mut transaction = self.pool.begin().await?;

        // A component can have any number of immutable historical releases,
        // but exactly one release is advertised by the component map. Keep
        // the selection change and insert in one transaction so readers can
        // never observe a half-switched component.
        sqlx::query(
            "UPDATE component_releases SET is_current = 0, updated_at_unix = ?2 \
             WHERE component_id = ?1",
        )
        .bind(record.component_id)
        .bind(received_at_unix)
        .execute(&mut *transaction)
        .await
        .map_err(|error| anyhow::anyhow!("failed to clear current component release: {error}"))?;

        sqlx::query(
            "INSERT INTO component_releases \
             (digest_hex, component_id, version, catalog_ref, display_name, component_kind, execution_mode, \
              signing_key_id, publisher_id, status, channel, visibility, is_current, \
              release_json, received_at_unix, activated_at_unix, updated_at_unix) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 'active', 'development', \
                     'private', 1, ?10, ?11, ?11, ?11)",
        )
        .bind(record.digest_hex)
        .bind(record.component_id)
        .bind(record.version)
        .bind(record.catalog_ref)
        .bind(record.display_name)
        .bind(record.component_kind)
        .bind(record.execution_mode)
        .bind(record.signing_key_id)
        .bind(record.publisher_id)
        .bind(record.release_json)
        .bind(received_at_unix)
        .execute(&mut *transaction)
        .await
        .map_err(|error| anyhow::anyhow!("failed to insert component release: {error}"))?;
        transaction.commit().await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn publishing_a_new_version_switches_the_component_map_selection() {
        let directory = tempfile::tempdir().unwrap();
        let database_url = format!("sqlite://{}", directory.path().join("vgate.db").display());
        let store = SqliteStore::connect(&database_url).await.unwrap();

        store
            .insert(NewRelease {
                digest_hex: "component-a-v1",
                component_id: "component-a",
                version: "1.0.0",
                catalog_ref: "catalog/component-a",
                display_name: "Component A",
                component_kind: "extractor",
                execution_mode: "job",
                signing_key_id: "development",
                publisher_id: "test",
                release_json: br#"{"version":"1.0.0"}"#,
            })
            .await
            .unwrap();
        store
            .insert(NewRelease {
                digest_hex: "component-b-v1",
                component_id: "component-b",
                version: "1.0.0",
                catalog_ref: "catalog/component-b",
                display_name: "Component B",
                component_kind: "service",
                execution_mode: "resident",
                signing_key_id: "development",
                publisher_id: "test",
                release_json: br#"{"version":"1.0.0"}"#,
            })
            .await
            .unwrap();
        store
            .insert(NewRelease {
                digest_hex: "component-a-v2",
                component_id: "component-a",
                version: "2.0.0",
                catalog_ref: "catalog/component-a",
                display_name: "Component A",
                component_kind: "extractor",
                execution_mode: "job",
                signing_key_id: "development",
                publisher_id: "test",
                release_json: br#"{"version":"2.0.0"}"#,
            })
            .await
            .unwrap();

        let current = store.get_current_releases().await.unwrap();
        assert_eq!(current.len(), 2);
        assert_eq!(current[0].component_id, "component-a");
        assert_eq!(current[0].version, "2.0.0");
        assert!(current[0].is_current);
        assert_eq!(current[0].status, "active");
        assert_eq!(current[0].channel, "development");
        assert_eq!(current[0].visibility, "private");
        assert!(current[0].activated_at_unix.is_some());
        assert_eq!(current[1].component_id, "component-b");
        assert_eq!(current[1].version, "1.0.0");

        let historical = store
            .get_by_digest("component-a-v1")
            .await
            .unwrap()
            .unwrap();
        assert!(!historical.is_current);
        assert_eq!(historical.version, "1.0.0");

        sqlx::query(
            "UPDATE component_releases SET status = 'revoked', revoked_at_unix = 2 \
             WHERE component_id = 'component-b'",
        )
        .execute(&store.pool)
        .await
        .unwrap();
        let current = store.get_current_releases().await.unwrap();
        assert_eq!(current.len(), 1, "revoked releases must not be advertised");
        assert_eq!(current[0].component_id, "component-a");
    }
}
