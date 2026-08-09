use thiserror::Error;

#[derive(Debug, Error)]
pub enum WorkerError {
    #[error("invalid job: {0}")]
    Invalid(String),

    #[error("job is not authorized: {0}")]
    Unauthorized(String),

    #[error("artifact failure: {0}")]
    Artifact(String),

    #[error("component compilation failed: {0}")]
    Compilation(String),

    #[error("component execution failed: {message}")]
    Execution { message: String, retryable: bool },

    #[error("result publication failed: {0}")]
    Publication(String),

    #[error("required audit publication failed: {0}")]
    Audit(String),
}

impl WorkerError {
    pub fn retryable(&self) -> bool {
        match self {
            Self::Execution { retryable, .. } => *retryable,
            Self::Artifact(_) | Self::Publication(_) | Self::Audit(_) => true,
            Self::Invalid(_) | Self::Unauthorized(_) | Self::Compilation(_) => false,
        }
    }
}
