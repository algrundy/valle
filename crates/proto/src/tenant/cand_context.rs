use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CandidateConext {
    pub candidate_set_id: String,
    pub ingestion_id: String,
    pub source_type: String,
    pub schema_id: String,
    pub schema_revision: u32,

}