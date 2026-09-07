//! Job-specific end-to-end acceptance for the local Docker runtime.

use std::{sync::Arc, time::Duration};

use object_store::{ObjectStore, ObjectStoreExt, aws::AmazonS3Builder, path::Path};
use serde::{Deserialize, Serialize};
use valle_core::transport::{ResultEnvelope, WorkEnvelope};

use crate::{
    proto::aux::{boolean, optional, required},
    service::ControlPlane,
};

use super::{AcceptanceArgs, schedule};
use crate::deploy::runtime::docker::{COMMANDS_STREAM, DEAD_LETTER_STREAM};


pub const POLL_INTERVAL: Duration = Duration::from_millis(500);

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Check {
    pub name: &'static str,
    pub passed: bool,
    pub detail: String,
}

impl Check {
    pub fn pass(name: &'static str, detail: impl Into<String>) -> Self {
        Self {
            name,
            passed: true,
            detail: detail.into(),
        }
    }

    pub fn fail(name: &'static str, detail: impl Into<String>) -> Self {
        Self {
            name,
            passed: false,
            detail: detail.into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AcceptanceReport {
    pub world_id: String,
    pub runner_id: String,
    pub job_id: String,
    pub execution_id: String,
    pub trace_id: String,
    pub passed: bool,
    pub checks: Vec<Check>,
}

impl AcceptanceReport {
    pub fn new(identity: &JobIdentity, checks: Vec<Check>) -> Self {
        Self {
            world_id: identity.world_id.clone(),
            runner_id: identity.runner_id.clone(),
            job_id: identity.job_id.clone(),
            execution_id: identity.execution_id.clone(),
            trace_id: identity.trace_id.clone(),
            passed: checks.iter().all(|check| check.passed),
            checks,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobIdentity {
    pub world_id: String,
    pub runner_id: String,
    pub job_id: String,
    pub execution_id: String,
    pub trace_id: String,
}

impl JobIdentity {
    pub fn matches_result(&self, result: &ResultEnvelope) -> bool {
        result.system_id == self.world_id
            && result.tram_id == self.runner_id
            && result.job_id == self.job_id
            && result.execution_id == self.execution_id
            && result.trace_id == self.trace_id
    }

    pub fn matches_work(&self, work: &WorkEnvelope) -> bool {
        work.system_id == self.world_id
            && work.tram_id == self.runner_id
            && work.job.id == self.job_id
            && work.job.execution.execution_id == self.execution_id
            && work.job.execution.trace_id == self.trace_id
    }
}

#[derive(Debug, Deserialize)]
pub struct DeadLetter {
    pub reason: String,
    pub payload: Vec<u8>,
}