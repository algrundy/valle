use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JobEnvelope {
    pub job_id: String,
    pub job_type: JobType,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum JobType {
    ExtractDocument { document_id: String },

    ReindexDocument { document_id: String },

    RefreshMentions { document_id: String },
}
