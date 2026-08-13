//pub mod compose;
pub mod controller;
pub mod plan;
pub mod publish;

use serde::{Deserialize, Serialize};
use virgil_core::plans::LanePlan;

pub const MAXIMUM_PLAN_BYTES: usize = 4 * 1024 * 1024;

#[derive(Debug, Clone)]
pub struct CompiledPlan {
    pub plan: LanePlan,
    pub bytes: Vec<u8>,
    pub digest: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PublishedPlan {
    pub store_id: String,
    pub bucket: String,
    pub key: String,
    pub digest_algorithm: String,
    pub digest: String,
    pub size_bytes: u64,
}

pub fn compile(bytes: &[u8]) -> anyhow::Result<CompiledPlan> {
    anyhow::ensure!(!bytes.is_empty(), "deployment plan is empty");
    anyhow::ensure!(
        bytes.len() <= MAXIMUM_PLAN_BYTES,
        "deployment plan exceeds the {MAXIMUM_PLAN_BYTES}-byte limit"
    );
    let plan: LanePlan = serde_json::from_slice(bytes)?;
    plan.validate()?;
    let bytes = serde_json::to_vec(&plan)?;
    let digest = blake3::hash(&bytes).to_hex().to_string();
    Ok(CompiledPlan {
        plan,
        bytes,
        digest,
    })
}

impl CompiledPlan {
    pub fn object_key(&self) -> String {
        format!(
            "deployments/{}/{}/{}.json",
            self.plan.subsystem_id, self.plan.lane_id, self.digest
        )
    }

    pub fn reference(&self, store_id: &str, bucket: &str) -> PublishedPlan {
        PublishedPlan {
            store_id: store_id.to_owned(),
            bucket: bucket.to_owned(),
            key: self.object_key(),
            digest_algorithm: "blake3".to_owned(),
            digest: self.digest.clone(),
            size_bytes: self.bytes.len() as u64,
        }
    }
}
