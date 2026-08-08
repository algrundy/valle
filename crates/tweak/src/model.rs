use std::sync::Arc;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct TenantId(String);

impl TenantId {
    pub fn from_authenticated_claim(value: impl Into<String>) -> anyhow::Result<Self> {
        let value = value.into();
        anyhow::ensure!(!value.trim().is_empty(), "authenticated tenant id is empty");
        Ok(Self(value))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// A server-created capability. Its routes are already scoped to one tenant;
/// adapters do not select private data by adding a tenant-id filter.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrivateStorageCapability {
    tenant_id: TenantId,
    cell_id: String,
    clickhouse_database: String,
    clickhouse_credential_ref: String,
    tantivy_index: String,
    minio_bucket: String,
    minio_credential_ref: String,
    authorization_revision: u64,
}

impl PrivateStorageCapability {
    #[allow(clippy::too_many_arguments)]
    pub fn from_authenticated_route(
        tenant_id: TenantId,
        cell_id: impl Into<String>,
        clickhouse_database: impl Into<String>,
        clickhouse_credential_ref: impl Into<String>,
        tantivy_index: impl Into<String>,
        minio_bucket: impl Into<String>,
        minio_credential_ref: impl Into<String>,
        authorization_revision: u64,
    ) -> anyhow::Result<Self> {
        let capability = Self {
            tenant_id,
            cell_id: cell_id.into(),
            clickhouse_database: clickhouse_database.into(),
            clickhouse_credential_ref: clickhouse_credential_ref.into(),
            tantivy_index: tantivy_index.into(),
            minio_bucket: minio_bucket.into(),
            minio_credential_ref: minio_credential_ref.into(),
            authorization_revision,
        };
        capability.validate()?;
        Ok(capability)
    }

    fn validate(&self) -> anyhow::Result<()> {
        for (label, value) in [
            ("cell id", self.cell_id.as_str()),
            ("ClickHouse database", self.clickhouse_database.as_str()),
            (
                "ClickHouse credential reference",
                self.clickhouse_credential_ref.as_str(),
            ),
            ("Tantivy index", self.tantivy_index.as_str()),
            ("MinIO bucket", self.minio_bucket.as_str()),
            (
                "MinIO credential reference",
                self.minio_credential_ref.as_str(),
            ),
        ] {
            anyhow::ensure!(!value.trim().is_empty(), "{label} is empty");
        }
        anyhow::ensure!(
            self.authorization_revision > 0,
            "authorization revision must be positive"
        );
        Ok(())
    }

    pub fn tenant_id(&self) -> &TenantId {
        &self.tenant_id
    }
    pub fn cell_id(&self) -> &str {
        &self.cell_id
    }
    pub fn clickhouse_database(&self) -> &str {
        &self.clickhouse_database
    }
    pub fn clickhouse_credential_ref(&self) -> &str {
        &self.clickhouse_credential_ref
    }
    pub fn tantivy_index(&self) -> &str {
        &self.tantivy_index
    }
    pub fn minio_bucket(&self) -> &str {
        &self.minio_bucket
    }
    pub fn minio_credential_ref(&self) -> &str {
        &self.minio_credential_ref
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "visibility", rename_all = "snake_case")]
pub enum WorkScope {
    Public,
    Private {
        capability: Arc<PrivateStorageCapability>,
    },
}

/// Compile-time routing wrappers. Their fields are private, so an adapter
/// cannot manufacture private work from a public item or vice versa.
#[derive(Debug, Clone)]
pub struct PublicWork(pub(crate) Arc<EnrichmentWork>);

impl PublicWork {
    pub fn work(&self) -> &Arc<EnrichmentWork> {
        &self.0
    }
}

#[derive(Debug, Clone)]
pub struct PrivateWork {
    pub(crate) work: Arc<EnrichmentWork>,
    pub(crate) capability: Arc<PrivateStorageCapability>,
}

impl PrivateWork {
    pub fn work(&self) -> &Arc<EnrichmentWork> {
        &self.work
    }

    pub fn capability(&self) -> &Arc<PrivateStorageCapability> {
        &self.capability
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StructuredDocumentRef {
    pub document_id: String,
    pub extraction_revision: u32,
    pub bucket: String,
    pub object_key: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FactBatchRef {
    pub fact_batch_id: String,
    pub predicate_revision: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum EnrichmentInput {
    Document { document: StructuredDocumentRef },
    Facts { facts: FactBatchRef },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EnrichmentWork {
    pub work_id: String,
    pub scope: WorkScope,
    pub input: EnrichmentInput,
    pub plan_revision: u32,
}

impl EnrichmentWork {
    pub fn needs_analytics(&self) -> bool {
        matches!(self.input, EnrichmentInput::Facts { .. })
    }

    pub fn needs_search(&self) -> bool {
        true
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Target {
    Analytics,
    Search,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TargetState {
    Pending,
    Running,
    Complete,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkProgress {
    pub work_id: String,
    pub analytics: TargetState,
    pub search: TargetState,
    pub updated_at: DateTime<Utc>,
}

impl WorkProgress {
    pub fn is_complete(&self) -> bool {
        self.analytics == TargetState::Complete && self.search == TargetState::Complete
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClaimResult {
    Claimed,
    AlreadyRunning,
    AlreadyComplete,
}
