#![allow(dead_code)]
use std::{collections::BTreeMap, io::Write, path::Path};
use valle_core::context::DataScope;
use vcapture::{
    instructions::TemplateRef,
    page::{PageFetchJob, PageFetchSubmission, PageMethod, sign_submission},
};
use vdupe::page::{PageAuthority, ProducerGrant};

pub const PRODUCER: &str = "deno-simple";
pub const KEY: &[u8] = b"0123456789abcdef0123456789abcdef-local-test-key";

pub fn write_key(dir: &Path, name: &str, key: &[u8]) -> std::path::PathBuf {
    use std::os::unix::fs::OpenOptionsExt;
    let path = dir.join(name);
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .truncate(true)
        .write(true)
        .mode(0o600)
        .open(&path)
        .unwrap();
    file.write_all(key).unwrap();
    path
}

pub fn authority(dir: &Path, suffix: &str) -> PageAuthority {
    let key_file = write_key(dir, "producer.key", KEY);
    PageAuthority {
        namespace: format!("page-test-{suffix}"),
        dataset_revision: "pages-v1".into(),
        scope: DataScope::Public,
        input_subject: format!("vdupe.pagetest.{suffix}.submit"),
        work_subject: format!("vdupe.pagetest.{suffix}.work"),
        receipt_subject: format!("vdupe.pagetest.{suffix}.receipt"),
        failure_subject: format!("vdupe.pagetest.{suffix}.failure"),
        dead_letter_subject: format!("vdupe.pagetest.{suffix}.dlq"),
        consumer_name: format!("pagetest-{suffix}"),
        producers: BTreeMap::from([(
            PRODUCER.to_owned(),
            ProducerGrant {
                key_file,
                targets: vec!["example-docs".into()],
                user_agent_profiles: vec!["research".into()],
                capture_policies: vec!["html-evidence".into()],
                templates: vec![TemplateRef::fetch_page()],
            },
        )]),
    }
}

pub fn job(path: &str, window: &str) -> PageFetchJob {
    PageFetchJob {
        schema_version: 1,
        target: "example-docs".into(),
        method: PageMethod::Get,
        path: path.into(),
        user_agent_profile: "research".into(),
        capture_policy: "html-evidence".into(),
        observation_key: format!("docs@{window}"),
        instruction: TemplateRef::fetch_page(),
        producer_ref: None,
    }
}

pub fn submission(jobs: Vec<PageFetchJob>) -> PageFetchSubmission {
    PageFetchSubmission {
        schema_version: 1,
        producer_id: PRODUCER.into(),
        jobs,
    }
}

/// Returns (payload bytes, signature header value).
pub fn signed(submission: &PageFetchSubmission) -> (Vec<u8>, String) {
    let payload = serde_json::to_vec(submission).unwrap();
    let signature = sign_submission(KEY, &payload).unwrap();
    (payload, signature)
}

pub struct TempDir(std::path::PathBuf);
impl TempDir {
    pub fn path(&self) -> &std::path::Path {
        &self.0
    }
}
impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
pub fn tempdir() -> TempDir {
    let path = std::env::temp_dir().join(format!(
        "vdupe-page-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&path).unwrap();
    TempDir(path)
}
