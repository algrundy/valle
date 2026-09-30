//! Versioned, operator-pinned instruction sets for bounded multi-step fetches.
//!
//! A job only *names* a template (`id` + `revision`); the steps and limits come
//! from operator configuration. Steps are data, never code. Only `fetch_page`
//! is executable in v1; every other step name is rejected explicitly so a
//! template written for a later executor fails loudly instead of being skipped.
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::fmt;

pub const INSTRUCTION_SCHEMA_VERSION: u32 = 1;
/// The built-in single-fetch template every page job can use.
pub const FETCH_PAGE_TEMPLATE: &str = "fetch-page";

/// Step names reserved for future executors. Recognised so the error says
/// "unsupported" rather than "unknown"; none of them may run in v1.
const RESERVED_STEPS: &[&str] = &[
    "follow_link",
    "paginate",
    "submit_form",
    "wait",
    "extract",
    "script",
    "evaluate",
];

const MAX_STEPS: u32 = 16;
const MAX_FETCHES: u32 = 32;
const MAX_TOTAL_BYTES: u64 = 1 << 30;
const MAX_DURATION_MS: u64 = 10 * 60 * 1000;

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TemplateRef {
    pub id: String,
    pub revision: u32,
}

impl TemplateRef {
    pub fn fetch_page() -> Self {
        Self {
            id: FETCH_PAGE_TEMPLATE.into(),
            revision: 1,
        }
    }

    pub fn validate(&self) -> Result<()> {
        crate::validate_token("template id", &self.id, 64)?;
        ensure!(self.revision >= 1, "template revision must be >= 1");
        Ok(())
    }
}

impl fmt::Display for TemplateRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}@{}", self.id, self.revision)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InstructionLimits {
    /// Steps executed per job.
    pub max_steps: u32,
    /// HTTP exchanges per job, *including* redirect hops.
    pub max_fetches: u32,
    /// Response bytes across all steps.
    pub max_total_bytes: u64,
    /// Wall-clock budget for the whole job.
    pub max_duration_ms: u64,
}

impl InstructionLimits {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            (1..=MAX_STEPS).contains(&self.max_steps),
            "max_steps must be 1..={MAX_STEPS}"
        );
        ensure!(
            (1..=MAX_FETCHES).contains(&self.max_fetches),
            "max_fetches must be 1..={MAX_FETCHES}"
        );
        ensure!(
            (1..=MAX_TOTAL_BYTES).contains(&self.max_total_bytes),
            "max_total_bytes must be 1..={MAX_TOTAL_BYTES}"
        );
        ensure!(
            (1..=MAX_DURATION_MS).contains(&self.max_duration_ms),
            "max_duration_ms must be 1..={MAX_DURATION_MS}"
        );
        Ok(())
    }
}

/// Operator-authored document, as it appears in configuration.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InstructionSetDocument {
    pub schema_version: u32,
    pub template: TemplateRef,
    pub limits: InstructionLimits,
    /// Each step is `{"op": "<name>", ...params}`. Parsed by [`InstructionSet::parse`].
    pub steps: Vec<serde_json::Value>,
}

/// Fetch the job's own (method, relative path) under the job's target alias.
/// It deliberately has no parameters: the origin, method and path are never
/// template- or step-supplied, they come from the validated job.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FetchPageStep {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    FetchPage(FetchPageStep),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InstructionError {
    UnsupportedStep(String),
    UnknownStep(String),
    Invalid(String),
}

impl fmt::Display for InstructionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnsupportedStep(op) => write!(
                f,
                "instruction step `{op}` is not supported by this executor"
            ),
            Self::UnknownStep(op) => write!(f, "unknown instruction step `{op}`"),
            Self::Invalid(reason) => write!(f, "invalid instruction set: {reason}"),
        }
    }
}

impl std::error::Error for InstructionError {}

/// A validated instruction set: pinned template, bounded limits, executable steps.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstructionSet {
    template: TemplateRef,
    limits: InstructionLimits,
    steps: Vec<Step>,
}

impl InstructionSet {
    pub fn parse(document: &InstructionSetDocument) -> Result<Self, InstructionError> {
        let invalid = |e: anyhow::Error| InstructionError::Invalid(e.to_string());
        if document.schema_version != INSTRUCTION_SCHEMA_VERSION {
            return Err(InstructionError::Invalid(format!(
                "unsupported instruction schema {}",
                document.schema_version
            )));
        }
        document.template.validate().map_err(invalid)?;
        document.limits.validate().map_err(invalid)?;
        if document.steps.is_empty() || document.steps.len() as u32 > document.limits.max_steps {
            return Err(InstructionError::Invalid(
                "step count must be 1..=limits.max_steps".into(),
            ));
        }
        let mut steps = Vec::with_capacity(document.steps.len());
        for raw in &document.steps {
            let object = raw
                .as_object()
                .ok_or_else(|| InstructionError::Invalid("step must be an object".into()))?;
            let op = object
                .get("op")
                .and_then(|v| v.as_str())
                .ok_or_else(|| InstructionError::Invalid("step is missing `op`".into()))?;
            let mut params = object.clone();
            params.remove("op");
            match op {
                "fetch_page" => {
                    let step: FetchPageStep = serde_json::from_value(params.into())
                        .map_err(|e| InstructionError::Invalid(format!("fetch_page: {e}")))?;
                    steps.push(Step::FetchPage(step));
                }
                op if RESERVED_STEPS.contains(&op) => {
                    return Err(InstructionError::UnsupportedStep(op.to_owned()));
                }
                op => return Err(InstructionError::UnknownStep(op.chars().take(64).collect())),
            }
        }
        // v1 executes exactly one fetch. Multi-step sequencing needs a richer
        // executor (and a capture-per-step contract) before it can be enabled.
        if steps.len() != 1 {
            return Err(InstructionError::UnsupportedStep(
                "multi-step sequence".into(),
            ));
        }
        Ok(Self {
            template: document.template.clone(),
            limits: document.limits,
            steps,
        })
    }

    pub fn template(&self) -> &TemplateRef {
        &self.template
    }

    pub fn limits(&self) -> InstructionLimits {
        self.limits
    }

    pub fn steps(&self) -> &[Step] {
        &self.steps
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn document(steps: serde_json::Value) -> InstructionSetDocument {
        serde_json::from_value(json!({
            "schema_version": 1,
            "template": {"id": "fetch-page", "revision": 1},
            "limits": {"max_steps": 2, "max_fetches": 6, "max_total_bytes": 1048576, "max_duration_ms": 30000},
            "steps": steps,
        }))
        .unwrap()
    }

    #[test]
    fn fetch_page_is_the_only_executable_step() {
        let set = InstructionSet::parse(&document(json!([{"op": "fetch_page"}]))).unwrap();
        assert_eq!(set.steps(), &[Step::FetchPage(FetchPageStep {})]);
        assert_eq!(set.template().to_string(), "fetch-page@1");
    }

    #[test]
    fn unsupported_and_unknown_steps_are_rejected_explicitly() {
        assert_eq!(
            InstructionSet::parse(&document(json!([{"op": "script", "source": "fetch('x')"}]))),
            Err(InstructionError::UnsupportedStep("script".into()))
        );
        assert_eq!(
            InstructionSet::parse(&document(json!([{"op": "teleport"}]))),
            Err(InstructionError::UnknownStep("teleport".into()))
        );
        assert!(matches!(
            InstructionSet::parse(&document(
                json!([{"op": "fetch_page"}, {"op": "fetch_page"}])
            )),
            Err(InstructionError::UnsupportedStep(_))
        ));
    }

    #[test]
    fn steps_cannot_carry_origins_or_paths() {
        assert!(matches!(
            InstructionSet::parse(&document(
                json!([{"op": "fetch_page", "url": "https://evil.example/"}])
            )),
            Err(InstructionError::Invalid(_))
        ));
    }

    #[test]
    fn limits_are_bounded() {
        let mut doc = document(json!([{"op": "fetch_page"}]));
        doc.limits.max_fetches = 0;
        assert!(InstructionSet::parse(&doc).is_err());
        doc.limits.max_fetches = 1;
        doc.limits.max_duration_ms = u64::MAX;
        assert!(InstructionSet::parse(&doc).is_err());
        doc.limits.max_duration_ms = 1000;
        doc.schema_version = 2;
        assert!(InstructionSet::parse(&doc).is_err());
    }
}
