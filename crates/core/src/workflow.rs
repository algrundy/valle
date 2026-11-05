//! A small, deployment-pinned workflow map carried with each routed job.
//! The map is authority only after Vroster compares it with the active plan;
//! an incoming envelope cannot grant itself a new destination.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use crate::{
    components::ContractId,
    context::ExecutionContext,
    jobs::{NativeServiceTarget, TypedObjectRef},
    objects::{SignedObjectRef, validate_token},
};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkflowPlan {
    pub schema_version: u32,
    pub deployment_id: String,
    pub world_id: String,
    /// Maximum executed jobs on one branch, including its initial job.
    pub max_hops: u32,
    pub routes: Vec<WorkflowRoute>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkflowRoute {
    pub id: String,
    pub from_binding_id: String,
    pub from_tram_id: String,
    pub contract: ContractId,
    pub to_binding_id: String,
    pub to_tram_id: String,
    pub to_subject: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub descriptor_ref: Option<SignedObjectRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub native_service: Option<NativeServiceTarget>,
    /// Set for a route into a catalog transform service. Such a route is
    /// never dispatched directly: Valled admits each job and pins the active
    /// revision of this definition atomically with it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transform_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkflowCompletion {
    pub job_id: String,
    pub binding_id: String,
    pub output_index: u32,
    pub contract: ContractId,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkflowState {
    pub plan: WorkflowPlan,
    #[serde(default)]
    pub trail: Vec<WorkflowCompletion>,
}

/// One routed job a workflow router asks Valled to admit, instead of
/// dispatching it itself, because its target runs catalog transforms.
///
/// Nothing here selects a definition or revision: the route in the active
/// deployment names the definition, and Valled pins its active revision
/// atomically with the job. `dispatch_id` is the router's deterministic id for
/// (deployment, upstream job, route, output) and is the idempotency key, so a
/// redelivered result returns the job admitted the first time.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RoutedAdmission {
    pub world_id: String,
    pub route_id: String,
    pub dispatch_id: String,
    pub execution: ExecutionContext,
    pub input: TypedObjectRef,
    /// The next workflow state, including the completion that produced
    /// `input`. Its plan must name the active deployment and route.
    pub workflow: WorkflowState,
}

impl RoutedAdmission {
    pub fn validate(&self) -> anyhow::Result<()> {
        validate_token("world id", &self.world_id)?;
        validate_token("workflow route id", &self.route_id)?;
        validate_token("dispatch id", &self.dispatch_id)?;
        self.workflow.validate()
    }
}

impl WorkflowPlan {
    pub fn validate(&self) -> anyhow::Result<()> {
        anyhow::ensure!(self.schema_version == 1, "unsupported workflow plan schema");
        validate_token("deployment id", &self.deployment_id)?;
        validate_token("world id", &self.world_id)?;
        anyhow::ensure!(
            (1..=256).contains(&self.max_hops),
            "max_hops must be 1..=256"
        );
        anyhow::ensure!(self.routes.len() <= 128, "workflow has too many routes");
        anyhow::ensure!(
            serde_json::to_vec(self)?.len() <= 256 * 1024,
            "workflow plan exceeds 256 KiB"
        );
        let mut ids = BTreeSet::new();
        for route in &self.routes {
            validate_token("workflow route id", &route.id)?;
            anyhow::ensure!(ids.insert(&route.id), "duplicate workflow route id");
            validate_token("source binding", &route.from_binding_id)?;
            validate_token("source tram", &route.from_tram_id)?;
            validate_token("target binding", &route.to_binding_id)?;
            validate_token("target tram", &route.to_tram_id)?;
            anyhow::ensure!(
                route.to_subject.len() <= 255
                    && route.to_subject.split('.').all(|part| {
                        !part.is_empty()
                            && part.bytes().all(|byte| {
                                byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-')
                            })
                    }),
                "workflow route has an invalid exact subject"
            );
            match (&route.descriptor_ref, &route.native_service) {
                (Some(descriptor), None) => descriptor.validate()?,
                (None, Some(service)) => service.validate()?,
                _ => anyhow::bail!("workflow route must pin exactly one target"),
            }
            if let Some(transform_id) = &route.transform_id {
                crate::services::validate_transform_id(transform_id)?;
                anyhow::ensure!(
                    route
                        .native_service
                        .as_ref()
                        .is_some_and(|service| service.transform.is_none()),
                    "a transform route targets a native service and pins no revision itself"
                );
            }
        }
        Ok(())
    }
}

impl WorkflowState {
    pub fn validate(&self) -> anyhow::Result<()> {
        self.plan.validate()?;
        anyhow::ensure!(
            self.trail.len() <= self.plan.max_hops as usize,
            "workflow hop limit reached"
        );
        for entry in &self.trail {
            validate_token("completed job id", &entry.job_id)?;
            validate_token("completed binding id", &entry.binding_id)?;
        }
        Ok(())
    }
}

pub const DEPLOYMENT_SUBJECT_ROOT: &str = "valle.deployments";
pub const MAX_LABEL: usize = 63;

pub fn normalize_subject_token(value: &str, max: usize) -> String {
    let normalized: String = value
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect();
    let trimmed = normalized.trim_matches('-');
    let base = if trimmed.is_empty() { "valle" } else { trimmed };
    if base.len() <= max {
        base.to_string()
    } else {
        let hash = &blake3::hash(value.as_bytes()).to_hex()[..8];
        let head = base.chars().take(max.saturating_sub(9)).collect::<String>();
        format!("{}-{}", head.trim_end_matches('-'), hash)
    }
}

/// Produces a readable but identity-preserving token for a runner.
///
/// Plain lowercase DNS labels stay unchanged. Any normalization or
/// truncation appends a digest of the original bytes, so distinct legal
/// Valle identifiers such as `foo.bar`, `foo_bar`, and `foo-bar` cannot
/// collapse onto one Kubernetes object or JetStream consumer.
pub fn runner_token(value: &str, maximum: usize) -> String {
    let normalized = normalize_runner(value);
    if normalized == value && normalized.len() <= maximum {
        return normalized;
    }

    let hash = blake3::hash(value.as_bytes()).to_hex()[..8].to_owned();
    let head_capacity = maximum.saturating_sub(hash.len() + 1);
    let head = normalized
        .chars()
        .take(head_capacity)
        .collect::<String>()
        .trim_end_matches('-')
        .to_owned();
    if head.is_empty() {
        hash
    } else {
        format!("{head}-{hash}")
    }
}

fn normalize_runner(value: &str) -> String {
    let normalized = value
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() {
                character.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect::<String>();
    let normalized = normalized.trim_matches('-');
    if normalized.is_empty() {
        "valle".to_owned()
    } else {
        normalized.to_owned()
    }
}

pub fn source_commands_subject(deployment_id: &str, runner_id: &str) -> String {
    let dep = match uuid::Uuid::parse_str(deployment_id) {
        Ok(u) => u.simple().to_string(),
        Err(_) => normalize_subject_token(deployment_id, MAX_LABEL),
    };
    let run = runner_token(runner_id, MAX_LABEL);
    format!("{DEPLOYMENT_SUBJECT_ROOT}.{dep}.runners.{run}.commands")
}

/// Where a router sends a `RoutedAdmission` for Valled to admit. One subject
/// per deployment, so admission requests never mix with runner work.
pub fn admission_subject(deployment_id: &str) -> String {
    let dep = match uuid::Uuid::parse_str(deployment_id) {
        Ok(u) => u.simple().to_string(),
        Err(_) => normalize_subject_token(deployment_id, MAX_LABEL),
    };
    format!("{DEPLOYMENT_SUBJECT_ROOT}.{dep}.admissions")
}

pub fn workflow_consumer_name(deployment_id: &str, runner_id: &str) -> String {
    let dep = match uuid::Uuid::parse_str(deployment_id) {
        Ok(u) => u.simple().to_string(),
        Err(_) => normalize_subject_token(deployment_id, MAX_LABEL),
    };
    let run = runner_token(runner_id, MAX_LABEL);
    format!("vroster-{dep}-{run}")
}

pub fn dead_letter_subject(deployment_id: &str, runner_id: &str) -> String {
    let dep = match uuid::Uuid::parse_str(deployment_id) {
        Ok(u) => u.simple().to_string(),
        Err(_) => normalize_subject_token(deployment_id, MAX_LABEL),
    };
    let run = runner_token(runner_id, MAX_LABEL);
    format!("{DEPLOYMENT_SUBJECT_ROOT}.{dep}.runners.{run}.commands.dead")
}
