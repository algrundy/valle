use std::{collections::BTreeSet, sync::Arc};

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

/// Server-created routing authority. No secrets are stored here: credential
/// references are resolved by the private adapters inside the assigned cell.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrivateStorageCapability {
    tenant_id: TenantId,
    cell_id: String,
    clickhouse_database: String,
    clickhouse_credential_ref: String,
    candidate_bucket: String,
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
        candidate_bucket: impl Into<String>,
        minio_credential_ref: impl Into<String>,
        authorization_revision: u64,
    ) -> anyhow::Result<Self> {
        let value = Self {
            tenant_id,
            cell_id: cell_id.into(),
            clickhouse_database: clickhouse_database.into(),
            clickhouse_credential_ref: clickhouse_credential_ref.into(),
            candidate_bucket: candidate_bucket.into(),
            minio_credential_ref: minio_credential_ref.into(),
            authorization_revision,
        };
        for (name, field) in [
            ("cell", value.cell_id.as_str()),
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
        anyhow::ensure!(
            authorization_revision > 0,
            "authorization revision must be positive"
        );
        Ok(value)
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
    pub fn candidate_bucket(&self) -> &str {
        &self.candidate_bucket
    }
    pub fn minio_credential_ref(&self) -> &str {
        &self.minio_credential_ref
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "visibility", rename_all = "snake_case")]
pub enum DerivationScope {
    Public,
    Private {
        capability: Arc<PrivateStorageCapability>,
    },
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
    pub scope: DerivationScope,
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
        if let DerivationScope::Private { capability } = &self.scope {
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
    pub scope: DerivationScope,
    pub candidate_set_ids: Arc<[String]>,
}

impl DerivationJob {
    pub fn run_id(&self) -> String {
        let namespace = match &self.scope {
            DerivationScope::Public => "public".to_owned(),
            DerivationScope::Private { capability } => {
                format!("private:{}", capability.tenant_id().as_str())
            }
        };
        stable_id(&namespace, &self.job_id)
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
    pub(crate) plan: Arc<DerivationPlan>,
    pub(crate) candidates: Arc<[Arc<CandidateSet>]>,
}
impl PublicDerivationRequest {
    pub fn run_id(&self) -> &str {
        &self.run_id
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
    pub(crate) capability: Arc<PrivateStorageCapability>,
    pub(crate) plan: Arc<DerivationPlan>,
    pub(crate) candidates: Arc<[Arc<CandidateSet>]>,
}
impl PrivateDerivationRequest {
    pub fn run_id(&self) -> &str {
        &self.run_id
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
    pub scope: DerivationScope,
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
    pub scope: DerivationScope,
    pub expires_at: DateTime<Utc>,
}

pub(crate) fn stable_id(namespace: &str, value: &str) -> String {
    let mut hasher = blake3::Hasher::new();
    hasher.update(namespace.as_bytes());
    hasher.update(&[0]);
    hasher.update(value.as_bytes());
    hasher.finalize().to_hex().to_string()
}
