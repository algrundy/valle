//! Persistent fetch identity is deliberately independent of feedback chain identity.
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use valle_core::{
    components::ContractId,
    context::DataScope,
    objects::{ContentDigest, SignedObjectRef},
    transport::WorkEnvelope,
};

pub const MAX_BATCH: usize = 1_000;
pub const MAX_ENVELOPE_BYTES: usize = 8 * 1024 * 1024;

/// Canonical component input, with stable field ordering and explicit RPC options.
/// Only finalized history can be permanently deduplicated. Latest-page discovery
/// must run separately; historical pages always have an exclusive `before` anchor.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FetchRequest {
    /// Cluster identity (prefer genesis hash), NOT a provider URL or API key.
    pub cluster: String,
    pub operation: FetchOperation,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "method", rename_all = "snake_case", deny_unknown_fields)]
pub enum FetchOperation {
    GetTransaction {
        signature: String,
        encoding: TransactionEncoding,
        max_supported_transaction_version: u8,
    },
    GetSignaturesForAddress {
        address: String,
        before: String,
        until: Option<String>,
        limit: u16,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TransactionEncoding {
    Json,
    JsonParsed,
    Base64,
}

impl FetchRequest {
    pub fn validate(&self) -> Result<()> {
        crate::validate_token("cluster", &self.cluster)?;
        ensure!(self.cluster.len() <= 128, "cluster too long");
        match &self.operation {
            FetchOperation::GetTransaction { signature, .. } => {
                base58("signature", signature, 64, 88)?
            }
            FetchOperation::GetSignaturesForAddress {
                address,
                before,
                until,
                limit,
            } => {
                base58("address", address, 32, 44)?;
                base58("before signature", before, 64, 88)?;
                if let Some(until) = until {
                    base58("until signature", until, 64, 88)?;
                }
                ensure!((1..=1_000).contains(limit), "page limit must be 1..=1000");
            }
        }
        Ok(())
    }

    pub fn canonical_bytes(&self) -> Result<Vec<u8>> {
        self.validate()?;
        Ok(serde_json::to_vec(self)?)
    }

    pub fn digest(&self) -> Result<ContentDigest> {
        ContentDigest::blake3(blake3::hash(&self.canonical_bytes()?).to_hex().to_string())
    }

    /// The RPC adapter must use these exact parameters and a configured endpoint.
    /// Finality is fixed, so an unfinalized/missing response is never a completion.
    pub fn rpc_call(&self) -> (&'static str, serde_json::Value) {
        match &self.operation {
            FetchOperation::GetTransaction {
                signature,
                encoding,
                max_supported_transaction_version,
            } => (
                "getTransaction",
                serde_json::json!([signature, {
                    "commitment": "finalized", "encoding": encoding,
                    "maxSupportedTransactionVersion": max_supported_transaction_version
                }]),
            ),
            FetchOperation::GetSignaturesForAddress {
                address,
                before,
                until,
                limit,
            } => (
                "getSignaturesForAddress",
                serde_json::json!([address, {
                    "commitment": "finalized", "before": before, "until": until, "limit": limit
                }]),
            ),
        }
    }
}

fn base58(label: &str, value: &str, min: usize, max: usize) -> Result<()> {
    ensure!(
        (min..=max).contains(&value.len())
            && value.bytes().all(
                |b| b"123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz".contains(&b)
            ),
        "invalid {label}: expected base58 identifier"
    );
    Ok(())
}

/// Operator-owned authority. Never loaded from an incoming envelope.
/// One service instance admits one route and data scope; use separate configs
/// for different targets. Keys persist across deployments sharing this namespace.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Authority {
    pub namespace: String,
    /// Deliberate refresh knob, not an automatic deployment/run identifier.
    pub dataset_revision: String,
    pub cluster: String,
    pub system_id: String,
    pub tram_id: String,
    pub binding_id: String,
    pub descriptor_ref: SignedObjectRef,
    pub input_contract: ContractId,
    pub output_contract: ContractId,
    pub scope: DataScope,
    pub input_subject: String,
    pub work_subject: String,
    pub result_subject: String,
    pub dead_letter_subject: String,
    pub consumer_name: String,
}

impl Authority {
    pub fn validate(&self) -> Result<()> {
        for (label, value) in [
            ("namespace", &self.namespace),
            ("dataset revision", &self.dataset_revision),
            ("cluster", &self.cluster),
            ("system id", &self.system_id),
            ("tram id", &self.tram_id),
            ("binding id", &self.binding_id),
            ("consumer name", &self.consumer_name),
        ] {
            crate::validate_token(label, value)?;
            ensure!(value.len() <= 128, "{label} too long");
        }
        ensure!(
            !self.consumer_name.contains('.'),
            "consumer name cannot contain dots"
        );
        self.descriptor_ref.validate()?;
        let subjects = [
            &self.input_subject,
            &self.work_subject,
            &self.result_subject,
            &self.dead_letter_subject,
        ];
        for (index, subject) in subjects.iter().enumerate() {
            validate_subject(subject)?;
            ensure!(
                !subjects[..index].contains(subject),
                "subjects must be distinct"
            );
        }
        Ok(())
    }

    /// Same finalized transaction -> same key, even across wallets and runs.
    /// Scope is included to keep private tenants separate. Transport addresses,
    /// tracing IDs, provider URLs, input-object locations and job IDs aren't.
    pub fn key(&self, request: &FetchRequest) -> Result<String> {
        request.validate()?;
        ensure!(
            request.cluster == self.cluster,
            "request cluster is outside authority"
        );
        let bytes = serde_json::to_vec(&(
            "vdupe.fetch.v1",
            &self.namespace,
            &self.dataset_revision,
            &self.scope,
            &self.binding_id,
            &self.input_contract,
            &self.output_contract,
            request,
        ))?;
        Ok(blake3::hash(&bytes).to_hex().to_string())
    }

    pub fn prepare(&self, candidate: &FetchCandidate) -> Result<PreparedFetch> {
        self.validate()?;
        let key = self.key(&candidate.request)?;
        let mut work = candidate.work.clone();
        ensure!(
            work.schema_version == 1 && work.job.schema_version == 1,
            "unsupported work schema"
        );
        work.validate_for(&self.system_id, &self.tram_id)?;
        ensure!(
            work.job.binding_id == self.binding_id,
            "binding outside authority"
        );
        ensure!(
            work.job.descriptor_ref.as_ref() == Some(&self.descriptor_ref),
            "descriptor outside authority"
        );
        ensure!(
            work.job.execution.scope == self.scope,
            "data scope outside authority"
        );
        ensure!(
            work.job.execution.deadline_unix_ms.is_none(),
            "durable fetch jobs cannot have expiring execution deadlines"
        );
        ensure!(
            work.job.inputs.len() == 1,
            "fetch work must have exactly one canonical request input"
        );
        let input = &work.job.inputs[0];
        ensure!(
            input.contract == self.input_contract,
            "input contract outside authority"
        );
        let bytes = candidate.request.canonical_bytes()?;
        ensure!(
            *input.object.digest() == candidate.request.digest()?
                && input.object.size_bytes() == bytes.len() as u64
                && input.object.media_type() == "application/json",
            "input reference must contain the canonical fetch request bytes"
        );
        work.job.id = format!("fetch-{key}-0");
        work.job.idempotency_key = work.job.id.clone();
        work.job.attempt = 0;
        Ok(PreparedFetch {
            key,
            namespace: self.namespace.clone(),
            request: candidate.request.clone(),
            work_subject: self.work_subject.clone(),
            work,
        })
    }
}

pub fn validate_subject(subject: &str) -> Result<()> {
    ensure!(
        subject.len() <= 256
            && subject.split('.').all(|part| !part.is_empty()
                && part
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))),
        "expected exact NATS subject without wildcards"
    );
    Ok(())
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FetchCandidate {
    pub request: FetchRequest,
    pub work: WorkEnvelope,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FetchBatch {
    pub schema_version: u32,
    pub candidates: Vec<FetchCandidate>,
}

impl FetchBatch {
    pub fn prepare(&self, authority: &Authority) -> Result<Vec<PreparedFetch>> {
        ensure!(self.schema_version == 1, "unsupported fetch batch schema");
        ensure!(
            !self.candidates.is_empty() && self.candidates.len() <= MAX_BATCH,
            "batch must contain 1..=1000 candidates"
        );
        self.candidates
            .iter()
            .map(|item| authority.prepare(item))
            .collect()
    }
}

#[derive(Debug, Serialize)]
pub struct PreparedFetch {
    pub(crate) key: String,
    pub(crate) namespace: String,
    pub(crate) request: FetchRequest,
    pub(crate) work_subject: String,
    pub(crate) work: WorkEnvelope,
}
