//! Executor interface for operator-pinned instruction sets.
//!
//! v1 executes exactly one [`Step::FetchPage`]. The trait exists so bounded
//! multi-step templates (pagination, link following) can be added behind the
//! same pinned-template and limit checks, without letting jobs supply code.
use crate::fetch::{Fetcher, JobContext, JobError};
use async_trait::async_trait;
use vcapture::{
    capture::{CaptureRef, FailureCode},
    instructions::{InstructionSet, Step},
};

#[async_trait]
pub trait InstructionExecutor: Send + Sync {
    /// Runs every step within `set.limits()`. Returns the evidence capture.
    async fn execute(
        &self,
        set: &InstructionSet,
        ctx: &JobContext<'_>,
    ) -> Result<CaptureRef, JobError>;
}

pub struct PageExecutor {
    pub fetcher: Fetcher,
}

#[async_trait]
impl InstructionExecutor for PageExecutor {
    async fn execute(
        &self,
        set: &InstructionSet,
        ctx: &JobContext<'_>,
    ) -> Result<CaptureRef, JobError> {
        let mut capture = None;
        for step in set.steps() {
            match step {
                Step::FetchPage(_) if capture.is_none() => {
                    capture = Some(self.fetcher.fetch_page(ctx, set.limits()).await?);
                }
                // InstructionSet::parse already refuses multi-step sets; keep
                // the executor honest if that ever changes.
                Step::FetchPage(_) => {
                    return Err(JobError::Terminal(
                        FailureCode::UnsupportedInstruction,
                        "multi-step instruction sets are not supported".into(),
                    ));
                }
            }
        }
        capture.ok_or_else(|| {
            JobError::Terminal(
                FailureCode::UnsupportedInstruction,
                "instruction set has no executable step".into(),
            )
        })
    }
}
