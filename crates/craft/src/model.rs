use std::{collections::BTreeSet, sync::Arc};

use chrono::{DateTime, Utc};
use proto::tenant::context::{DataScope, ExecutionContext, TenantContext, TenantId};
use serde::{Deserialize, Serialize};


#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrivateStorageCapability {
    tenant: Arc<TenantContext>,
    clickhouse_database: String,
    clickhouse_credential_ref: String,
    candidate_bucket: String,
    minio_credential_ref: String,
}

impl PrivateStorageCapability {
    pub fn from_authenticated_route(
        tenant: Arc<TenantContext>,
        clickhouse_database: impl Into<String>,
        clickhouse_credential_ref: impl Into<String>,
        candidate_bucket: impl Into<String>,
        minio_credential_ref: impl Into<String>,
    ) -> anyhow::Result<Self> {
        let value = Self {
            tenant,
            clickhouse_database: clickhouse_database.into(),
            clickhouse_credential_ref: clickhouse_credential_ref.into(),
            candidate_bucket: candidate_bucket.into(),
            minio_credential_ref: minio_credential_ref.into(),
        };
        for (name, field) in [
            ("ClickHouse database", value.clickhouse_database.as_str()),
            (
                "ClickHouse credential",
                value.clickhouse_credential_ref.as_str(),
            ),
            ("candidate bucket", value.candidate_bucket.as_str()),
            ("MinIO credential", value.minio_credential_ref.as_str()),
        ] {
            anyhow::ensure!(!field.trim().is_empty(), "{name} is empty");
        }
        Ok(value)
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
    pub fn candidate_bucket(&self) -> &str {
        &self.candidate_bucket
    }
    pub fn minio_credential_ref(&self) -> &str {
        &self.minio_credential_ref
    }
}


#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CraftContext {
    execution: Arc<ExecutionContext>,
    private: Option<Arc<PrivateStorageCapability>>,
}

impl CraftContext {
    pub fn public(execution: Arc<ExecutionContext>) -> anyhow::Result<Self> {
        anyhow::ensure!(
            matches!(execution.scope, DataScope::Public),
            "public Craft context received private execution context"
        );
        Ok(Self {
            execution,
            private: None,
        })
    }

    pub fn private(
        execution: Arc<ExecutionContext>,
        capability: Arc<PrivateStorageCapability>,
    ) -> anyhow::Result<Self> {
        let tenant = execution.scope.private_tenant().ok_or_else(|| {
            anyhow::anyhow!("private Craft context received public execution context")
        })?;
        anyhow::ensure!(
            tenant == capability.tenant().as_ref(),
            "Craft capability does not match authenticated execution tenant"
        );
        Ok(Self {
            execution,
            private: Some(capability),
        })
    }

    pub fn execution(&self) -> &Arc<ExecutionContext> {
        &self.execution
    }
    pub fn tenant(&self) -> Option<&TenantContext> {
        self.execution.scope.private_tenant()
    }
    pub fn tenant_id(&self) -> Option<&TenantId> {
        self.tenant().map(TenantContext::tenant_id)
    }
    pub fn private_capability(&self) -> Option<&Arc<PrivateStorageCapability>> {
        self.private.as_ref()
    }
    pub fn is_public(&self) -> bool {
        matches!(self.execution.scope, DataScope::Public)
    }
    pub fn scope_key(&self) -> String {
        self.tenant().map_or_else(
            || "public".into(),
            |tenant| {
                format!(
                    "private:{}:{}",
                    tenant.cell_id(),
                    tenant.tenant_id().as_str()
                )
            },
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CandidateObject {
    pub bucket: String,
    pub object_key: String,
    pub checksum_blake3: String,
    pub rows: u64,
    pub bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CandidateSet {
    pub candidate_set_id: String,
    pub ingestion_id: String,
    pub source_type: String,
    pub schema_id: String,
    pub schema_revision: u32,
    pub context: Arc<CraftContext>,
    pub objects: Arc<[CandidateObject]>,
    pub sealed_at: DateTime<Utc>,
}

impl CandidateSet {
    pub fn total_rows(&self) -> u64 {
        self.objects.iter().map(|object| object.rows).sum()
    }
    pub fn validate(&self) -> anyhow::Result<()> {
        anyhow::ensure!(
            !self.objects.is_empty(),
            "sealed candidate set has no objects"
        );
        anyhow::ensure!(
            self.objects
                .iter()
                .all(|object| object.rows > 0 && object.bytes > 0),
            "candidate objects must be non-empty"
        );
        if let Some(capability) = self.context.private_capability() {
            anyhow::ensure!(
                self.objects
                    .iter()
                    .all(|object| object.bucket == capability.candidate_bucket()),
                "private candidate object escaped its tenant bucket"
            );
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DerivationJob {
    pub job_id: String,
    pub plan_id: String,
    pub plan_revision: u32,
    pub context: Arc<CraftContext>,
    pub candidate_set_ids: Arc<[String]>,
}

impl DerivationJob {
    pub fn run_id(&self) -> String {
        stable_id(&self.context.scope_key(), &self.job_id)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DerivationPlan {
    pub plan_id: String,
    pub revision: u32,
    pub predicate_id: String,
    pub predicate_revision: u32,
    pub required_sources: BTreeSet<String>,
    pub operation: String,
}

#[derive(Debug, Clone)]
pub struct PublicDerivationRequest {
    pub(crate) run_id: String,
    pub(crate) context: Arc<CraftContext>,
    pub(crate) plan: Arc<DerivationPlan>,
    pub(crate) candidates: Arc<[Arc<CandidateSet>]>,
}
impl PublicDerivationRequest {
    pub fn run_id(&self) -> &str {
        &self.run_id
    }
    pub fn context(&self) -> &Arc<CraftContext> {
        &self.context
    }
    pub fn plan(&self) -> &Arc<DerivationPlan> {
        &self.plan
    }
    pub fn candidates(&self) -> &Arc<[Arc<CandidateSet>]> {
        &self.candidates
    }
}

#[derive(Debug, Clone)]
pub struct PrivateDerivationRequest {
    pub(crate) run_id: String,
    pub(crate) context: Arc<CraftContext>,
    pub(crate) capability: Arc<PrivateStorageCapability>,
    pub(crate) plan: Arc<DerivationPlan>,
    pub(crate) candidates: Arc<[Arc<CandidateSet>]>,
}
impl PrivateDerivationRequest {
    pub fn run_id(&self) -> &str {
        &self.run_id
    }
    pub fn context(&self) -> &Arc<CraftContext> {
        &self.context
    }
    pub fn capability(&self) -> &Arc<PrivateStorageCapability> {
        &self.capability
    }
    pub fn plan(&self) -> &Arc<DerivationPlan> {
        &self.plan
    }
    pub fn candidates(&self) -> &Arc<[Arc<CandidateSet>]> {
        &self.candidates
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExecutionReceipt {
    pub run_id: String,
    pub facts_written: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FactBatchCommit {
    pub run_id: String,
    pub job_id: String,
    pub plan_id: String,
    pub plan_revision: u32,
    pub predicate_id: String,
    pub predicate_revision: u32,
    pub candidate_set_ids: Arc<[String]>,
    pub context: Arc<CraftContext>,
    pub input_rows: u64,
    pub facts_written: u64,
    pub committed_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TweakWorkItem {
    pub event_id: String,
    pub event_type: String,
    pub run_id: String,
    pub fact_batch: Arc<FactBatchCommit>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExpirationWork {
    pub candidate_set_id: String,
    pub context: Arc<CraftContext>,
    pub expires_at: DateTime<Utc>,
}

pub(crate) fn stable_id(namespace: &str, value: &str) -> String {
    let mut hasher = blake3::Hasher::new();
    hasher.update(namespace.as_bytes());
    hasher.update(&[0]);
    hasher.update(value.as_bytes());
    hasher.finalize().to_hex().to_string()
}
