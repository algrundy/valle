use std::sync::Arc;

use chrono::{DateTime, Utc};
use proto::tenant::context::{DataScope, ExecutionContext, TenantContext};
use serde::{Deserialize, Serialize};

/// Tweak's least-privilege routes for a single authenticated tenant.
/// Identity lives in the shared proto context; credentials remain local.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrivateStorageCapability {
    tenant: Arc<TenantContext>,
    clickhouse_database: String,
    clickhouse_credential_ref: String,
    tantivy_index: String,
    minio_bucket: String,
    minio_credential_ref: String,
}

impl PrivateStorageCapability {
    pub fn from_authenticated_route(
        tenant: Arc<TenantContext>,
        clickhouse_database: impl Into<String>,
        clickhouse_credential_ref: impl Into<String>,
        tantivy_index: impl Into<String>,
        minio_bucket: impl Into<String>,
        minio_credential_ref: impl Into<String>,
    ) -> anyhow::Result<Self> {
        let capability = Self {
            tenant,
            clickhouse_database: clickhouse_database.into(),
            clickhouse_credential_ref: clickhouse_credential_ref.into(),
            tantivy_index: tantivy_index.into(),
            minio_bucket: minio_bucket.into(),
            minio_credential_ref: minio_credential_ref.into(),
        };
        capability.validate()?;
        Ok(capability)
    }

    fn validate(&self) -> anyhow::Result<()> {
        for (label, value) in [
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
        Ok(())
    }

    pub fn tenant(&self) -> &Arc<TenantContext> {
        &self.tenant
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

/// Shared request identity plus Tweak's resolved storage authority.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TweakContext {
    execution: Arc<ExecutionContext>,
    private_capability: Option<Arc<PrivateStorageCapability>>,
}

impl TweakContext {
    pub fn public(execution: Arc<ExecutionContext>) -> anyhow::Result<Self> {
        anyhow::ensure!(
            matches!(execution.scope, DataScope::Public),
            "public Tweak context requires public execution scope"
        );
        Ok(Self {
            execution,
            private_capability: None,
        })
    }

    pub fn private(
        execution: Arc<ExecutionContext>,
        capability: Arc<PrivateStorageCapability>,
    ) -> anyhow::Result<Self> {
        let execution_tenant = execution.scope.private_tenant().ok_or_else(|| {
            anyhow::anyhow!("private Tweak context requires private execution scope")
        })?;
        anyhow::ensure!(
            execution_tenant == capability.tenant().as_ref(),
            "execution tenant does not match private storage capability"
        );
        Ok(Self {
            execution,
            private_capability: Some(capability),
        })
    }

    pub fn execution(&self) -> &Arc<ExecutionContext> {
        &self.execution
    }
    pub fn private_capability(&self) -> Option<&Arc<PrivateStorageCapability>> {
        self.private_capability.as_ref()
    }

    pub(crate) fn state_key(&self, work_id: &str) -> String {
        match self.execution.scope.private_tenant() {
            Some(tenant) => format!(
                "private:{}:{}:{work_id}",
                tenant.cell_id(),
                tenant.tenant_id().as_str()
            ),
            None => format!("public:{work_id}"),
        }
    }
}

#[derive(Debug, Clone)]
pub struct PublicWork(pub(crate) Arc<EnrichmentWork>);

impl PublicWork {
    pub fn work(&self) -> &Arc<EnrichmentWork> {
        &self.0
    }
    pub fn context(&self) -> &Arc<TweakContext> {
        &self.0.context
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
    pub fn context(&self) -> &Arc<TweakContext> {
        &self.work.context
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
    pub context: Arc<TweakContext>,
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
    pub execution_id: String,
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
