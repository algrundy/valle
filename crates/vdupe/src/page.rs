//! Page-fetch admission. Separate from the Solana `fetch` path: different
//! identity rules (observation-scoped, not permanent), authenticated producers,
//! and completion only on vnet's durable capture receipt.
use anyhow::{Context, Result, ensure};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, path::PathBuf};
use valle_core::context::DataScope;
use vcapture::{
    instructions::TemplateRef,
    page::{self, PageFetchJob, PageFetchSubmission, PageWork},
};

/// Operator-owned page authority. Never loaded from an incoming envelope, and
/// must not be writable by producers. Producer keys are referenced by path.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PageAuthority {
    pub namespace: String,
    /// Deliberate refresh knob shared by every observation in this namespace.
    pub dataset_revision: String,
    pub scope: DataScope,
    pub input_subject: String,
    pub work_subject: String,
    pub receipt_subject: String,
    pub failure_subject: String,
    pub dead_letter_subject: String,
    pub consumer_name: String,
    pub producers: BTreeMap<String, ProducerGrant>,
}

/// What one authenticated producer may request. Names only; vproxy's operator
/// config resolves them to origins, headers and limits.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProducerGrant {
    /// File containing the shared HMAC key (at least 32 bytes, mode 0600).
    pub key_file: PathBuf,
    pub targets: Vec<String>,
    pub user_agent_profiles: Vec<String>,
    pub capture_policies: Vec<String>,
    pub templates: Vec<TemplateRef>,
}

/// Authority plus loaded producer keys. Keys never appear in Debug output.
#[derive(Clone)]
pub struct LoadedPageAuthority {
    pub authority: PageAuthority,
    keys: BTreeMap<String, Vec<u8>>,
}

impl std::fmt::Debug for LoadedPageAuthority {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LoadedPageAuthority")
            .field("namespace", &self.authority.namespace)
            .field("producers", &self.keys.keys().collect::<Vec<_>>())
            .finish()
    }
}

impl PageAuthority {
    pub fn validate(&self) -> Result<()> {
        for (label, value) in [
            ("namespace", &self.namespace),
            ("dataset revision", &self.dataset_revision),
            ("consumer name", &self.consumer_name),
        ] {
            vcapture::validate_token(label, value, 128)?;
        }
        ensure!(
            !self.consumer_name.contains('.'),
            "consumer name cannot contain dots"
        );
        let subjects = [
            &self.input_subject,
            &self.work_subject,
            &self.receipt_subject,
            &self.failure_subject,
            &self.dead_letter_subject,
        ];
        for (index, subject) in subjects.iter().enumerate() {
            crate::fetch::validate_subject(subject)?;
            ensure!(
                !subjects[..index].contains(subject),
                "page subjects must be distinct"
            );
        }
        ensure!(
            !self.producers.is_empty(),
            "at least one producer is required"
        );
        for (id, grant) in &self.producers {
            vcapture::validate_token("producer id", id, 64)?;
            ensure!(
                !grant.targets.is_empty()
                    && !grant.user_agent_profiles.is_empty()
                    && !grant.capture_policies.is_empty()
                    && !grant.templates.is_empty(),
                "producer {id} must be granted at least one target, profile, policy and template"
            );
            for name in grant
                .targets
                .iter()
                .chain(&grant.user_agent_profiles)
                .chain(&grant.capture_policies)
            {
                vcapture::validate_token("granted name", name, 64)?;
            }
            for template in &grant.templates {
                template.validate()?;
            }
        }
        Ok(())
    }

    /// Reads producer keys, refusing group/world-readable key files.
    pub fn load(self) -> Result<LoadedPageAuthority> {
        self.validate()?;
        let mut keys = BTreeMap::new();
        for (id, grant) in &self.producers {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let mode = std::fs::metadata(&grant.key_file)
                    .with_context(|| format!("producer {id} key file"))?
                    .permissions()
                    .mode();
                ensure!(
                    mode & 0o077 == 0,
                    "producer {id} key file must not be group/world accessible"
                );
            }
            let key = std::fs::read(&grant.key_file)
                .with_context(|| format!("read producer {id} key file"))?;
            let key = key.trim_ascii().to_vec();
            ensure!(
                key.len() >= 32,
                "producer {id} key must be at least 32 bytes"
            );
            keys.insert(id.clone(), key);
        }
        Ok(LoadedPageAuthority {
            authority: self,
            keys,
        })
    }

    /// Stable across retries and duplicate submissions of one observation;
    /// different for a later observation window of the same URL. Excludes the
    /// producer ID, producer correlation ref and submission time.
    pub fn key(&self, job: &PageFetchJob) -> Result<String> {
        job.validate()?;
        let bytes = serde_json::to_vec(&(
            "vdupe.page.v1",
            &self.namespace,
            &self.dataset_revision,
            &self.scope,
            &job.target,
            job.method,
            &job.path,
            &job.user_agent_profile,
            &job.capture_policy,
            &job.instruction,
            &job.observation_key,
        ))?;
        Ok(blake3::hash(&bytes).to_hex().to_string())
    }
}

#[derive(Debug, Serialize)]
pub struct PreparedPage {
    pub(crate) key: String,
    pub(crate) capture_id: String,
    pub(crate) namespace: String,
    pub(crate) producer_id: String,
    pub(crate) observation_key: String,
    pub(crate) job: PageFetchJob,
    pub(crate) work_subject: String,
    pub(crate) work: PageWork,
}

impl PreparedPage {
    pub fn key(&self) -> &str {
        &self.key
    }
}

impl LoadedPageAuthority {
    /// Authenticates the exact payload bytes, then authorizes every job against
    /// the producer's grant. Any failure rejects the whole submission.
    pub fn prepare(&self, payload: &[u8], signature: Option<&str>) -> Result<Vec<PreparedPage>> {
        ensure!(
            payload.len() <= page::MAX_SUBMISSION_BYTES,
            "submission too large"
        );
        let submission: PageFetchSubmission =
            serde_json::from_slice(payload).context("invalid page submission")?;
        submission.validate()?;
        let key = self
            .keys
            .get(&submission.producer_id)
            .context("unknown producer")?;
        page::verify_submission(key, payload, signature.context("missing signature")?)?;
        let grant = &self.authority.producers[&submission.producer_id];
        self.prepare_authenticated(&submission, grant)
    }

    fn prepare_authenticated(
        &self,
        submission: &PageFetchSubmission,
        grant: &ProducerGrant,
    ) -> Result<Vec<PreparedPage>> {
        let authority = &self.authority;
        let admitted_at = Utc::now();
        submission
            .jobs
            .iter()
            .map(|job| {
                ensure!(
                    grant.targets.contains(&job.target),
                    "target not granted to producer"
                );
                ensure!(
                    grant.user_agent_profiles.contains(&job.user_agent_profile),
                    "user-agent profile not granted to producer"
                );
                ensure!(
                    grant.capture_policies.contains(&job.capture_policy),
                    "capture policy not granted to producer"
                );
                ensure!(
                    grant.templates.contains(&job.instruction),
                    "instruction template not granted to producer"
                );
                let key = authority.key(job)?;
                let capture_id = page::capture_id(&key)?;
                let work = PageWork {
                    schema_version: page::PAGE_WORK_SCHEMA_VERSION,
                    namespace: authority.namespace.clone(),
                    fetch_key: key.clone(),
                    capture_id: capture_id.clone(),
                    job_id: PageWork::job_id_for(&key, 0),
                    generation: 0,
                    producer_id: submission.producer_id.clone(),
                    evidence_required: true,
                    job: job.clone(),
                    admitted_at,
                };
                work.validate()?;
                Ok(PreparedPage {
                    key,
                    capture_id,
                    namespace: authority.namespace.clone(),
                    producer_id: submission.producer_id.clone(),
                    observation_key: job.observation_key.clone(),
                    job: job.clone(),
                    work_subject: authority.work_subject.clone(),
                    work,
                })
            })
            .collect()
    }
}
