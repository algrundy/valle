use super::{
    ComposerApi, manifest::resolve, submissions::SubmissionInbox, tests::complete_composition,
};
use crate::{
    AppState,
    proto::{
        CommitCompositionRequest, CommitIntent, Composition, GetCompositionSubmissionRequest,
        LoadCompositionRequest, SaveCompositionRequest, composer_service_server::ComposerService,
    },
};
use std::sync::{Arc, Mutex};
use tonic::{Code, Request, Status};
use valled::proto::domain::{
    CompositionSource, NewSubmission, SubmissionOutcome, SubmissionReceipt, SubmissionStatus,
};

#[derive(Default)]
pub(super) struct TestInbox {
    pub rows: Mutex<Vec<NewSubmission>>,
    /// What each created submission recorded about its saved revision.
    pub sources: Mutex<Vec<(uuid::Uuid, CompositionSource)>>,
    pub observation: Mutex<Option<SubmissionStatus>>,
    pub unavailable: bool,
}

#[test]
fn status_selects_the_latest_deployment_per_world_even_if_history_is_unordered() {
    use valled::proto::domain::SubmissionDeploymentStatus;
    let old = SubmissionDeploymentStatus {
        deployment_id: uuid::Uuid::from_u128(1),
        system_id: "one".into(),
        revision: 1,
        rollback_of: None,
        status: "failed".into(),
        created_at: std::time::SystemTime::UNIX_EPOCH.into(),
        runners: vec![],
    };
    let mut new = old.clone();
    new.deployment_id = uuid::Uuid::from_u128(2);
    new.revision = 2;
    new.status = "healthy".into();
    let mut other = old.clone();
    other.system_id = "two".into();
    let latest = super::submissions::latest_deployments(vec![new, other, old]);
    assert_eq!(latest.len(), 2);
    assert_eq!(latest[0].status, "healthy");
    assert_eq!(latest[1].system_id, "two");
}

#[tonic::async_trait]
impl SubmissionInbox for TestInbox {
    async fn submit_composition(
        &self,
        row: &NewSubmission,
        _world_id: &str,
        key_prefix: &str,
        source: &CompositionSource,
    ) -> Result<SubmissionReceipt, Status> {
        if self.unavailable {
            return Err(Status::unavailable("test database unavailable"));
        }
        let mut rows = self.rows.lock().unwrap();
        if let Some(existing) = rows
            .iter()
            .find(|old| old.idempotency_key == row.idempotency_key)
        {
            if existing.source_digest != row.source_digest {
                return Err(Status::already_exists("different source"));
            }
            return Ok(SubmissionReceipt {
                submission_id: existing.id,
                status: "pending".into(),
                source_digest: existing.source_digest.clone(),
                outcome: SubmissionOutcome::Replayed,
            });
        }
        if let Some(existing) = rows.iter().find(|old| {
            old.tenant_id == row.tenant_id
                && old.idempotency_key.starts_with(&format!("{key_prefix}:"))
        }) {
            if existing.source_digest != row.source_digest {
                return Err(Status::already_exists(
                    "a submission for this world is in progress",
                ));
            }
            return Ok(SubmissionReceipt {
                submission_id: existing.id,
                status: "pending".into(),
                source_digest: existing.source_digest.clone(),
                outcome: SubmissionOutcome::Replayed,
            });
        }
        rows.push(row.clone());
        self.sources.lock().unwrap().push((row.id, source.clone()));
        Ok(SubmissionReceipt {
            submission_id: row.id,
            status: "pending".into(),
            source_digest: row.source_digest.clone(),
            outcome: SubmissionOutcome::Created,
        })
    }
    async fn composition_source(
        &self,
        id: uuid::Uuid,
    ) -> Result<Option<CompositionSource>, Status> {
        Ok(self
            .sources
            .lock()
            .unwrap()
            .iter()
            .find(|(submission, _)| *submission == id)
            .map(|(_, source)| source.clone()))
    }
    async fn latest_composition_source(
        &self,
        space_id: &str,
        composition_id: &str,
    ) -> Result<Option<CompositionSource>, Status> {
        Ok(self
            .sources
            .lock()
            .unwrap()
            .iter()
            .rev()
            .find(|(_, source)| {
                source.space_id == space_id && source.composition_id == composition_id
            })
            .map(|(_, source)| source.clone()))
    }
    async fn status(&self, id: uuid::Uuid) -> Result<Option<SubmissionStatus>, Status> {
        Ok(self
            .observation
            .lock()
            .unwrap()
            .clone()
            .filter(|row| row.submission_id == id))
    }
    async fn running_deployments(
        &self,
        _space_id: &str,
    ) -> Result<Vec<valled::proto::domain::RunningDeploymentStatus>, Status> {
        Ok(vec![])
    }
}

/// Saves `composition` as the next revision through the public API and
/// returns the deploy request a client sends for exactly that revision.
pub(super) async fn saved_request(
    api: &ComposerApi,
    composition: Composition,
) -> CommitCompositionRequest {
    let base = api
        .load_composition(Request::new(LoadCompositionRequest {
            space_id: composition.space_id.clone(),
            composition_id: composition.composition_id.clone(),
            revision: 0,
        }))
        .await
        .map_or(0, |document| document.into_inner().revision);
    let saved = api
        .save_composition(Request::new(SaveCompositionRequest {
            composition: Some(composition.clone()),
            layout: None,
            base_revision: base,
        }))
        .await
        .expect("save succeeds")
        .into_inner();
    assert!(!saved.conflict);
    CommitCompositionRequest {
        expected_composition_digest: resolve(&composition).composition_digest,
        space_id: composition.space_id,
        composition_id: composition.composition_id,
        revision: saved.revision,
        composition: None,
        intent: CommitIntent::Deploy as i32,
        request_key: "one-attempt".into(),
    }
}

pub(super) async fn request(api: &ComposerApi) -> CommitCompositionRequest {
    saved_request(api, complete_composition()).await
}

#[tokio::test]
async fn missing_or_unavailable_database_never_returns_a_fake_acceptance() {
    let api = ComposerApi::new(AppState::default());
    let error = api
        .commit_composition(Request::new(request(&api).await))
        .await
        .unwrap_err();
    assert_eq!(error.code(), Code::FailedPrecondition);
    let api = ComposerApi::new(AppState::default()).with_inbox(Arc::new(TestInbox {
        unavailable: true,
        ..Default::default()
    }));
    assert_eq!(
        api.commit_composition(Request::new(request(&api).await))
            .await
            .unwrap_err()
            .code(),
        Code::Unavailable
    );
}

#[tokio::test]
async fn invalid_requests_never_reach_the_inbox() {
    let inbox = Arc::new(TestInbox::default());
    let api = ComposerApi::new(AppState::default()).with_inbox(inbox.clone());
    let mut missing_key = request(&api).await;
    missing_key.request_key.clear();
    assert_eq!(
        api.commit_composition(Request::new(missing_key))
            .await
            .unwrap_err()
            .code(),
        Code::InvalidArgument
    );
    for intent in [
        CommitIntent::Unspecified,
        CommitIntent::Retire,
        CommitIntent::Redeploy,
    ] {
        let mut unsupported = request(&api).await;
        unsupported.intent = intent as i32;
        assert_eq!(
            api.commit_composition(Request::new(unsupported))
                .await
                .unwrap_err()
                .code(),
            Code::Unimplemented
        );
    }
    let mut stale = request(&api).await;
    stale.expected_composition_digest.clear();
    assert!(
        !api.commit_composition(Request::new(stale))
            .await
            .unwrap()
            .into_inner()
            .accepted
    );
    let mut incomplete = complete_composition();
    incomplete.symbols[0].settings = None;
    let invalid = saved_request(&api, incomplete).await;
    assert!(
        !api.commit_composition(Request::new(invalid))
            .await
            .unwrap()
            .into_inner()
            .accepted
    );
    assert!(inbox.rows.lock().unwrap().is_empty());
}

#[tokio::test]
async fn changed_source_conflicts_but_another_space_has_its_own_identity() {
    let inbox = Arc::new(TestInbox::default());
    let api = ComposerApi::new(AppState::default()).with_inbox(inbox.clone());
    let original = api
        .commit_composition(Request::new(request(&api).await))
        .await
        .unwrap()
        .into_inner();
    let mut relabelled = complete_composition();
    relabelled.symbols[0].label = "Other filings".into();
    let changed = saved_request(&api, relabelled).await;
    assert_eq!(
        api.commit_composition(Request::new(changed))
            .await
            .unwrap_err()
            .code(),
        Code::AlreadyExists
    );
    let mut elsewhere = complete_composition();
    elsewhere.space_id = "other-space".into();
    let other_space = saved_request(&api, elsewhere).await;
    let other = api
        .commit_composition(Request::new(other_space))
        .await
        .unwrap()
        .into_inner();
    assert_ne!(original.submission_id, other.submission_id);
    let rows = inbox.rows.lock().unwrap();
    assert_ne!(rows[0].source_digest, rows[1].source_digest);
    assert_ne!(rows[0].idempotency_key, rows[1].idempotency_key);
}

#[tokio::test]
async fn a_second_request_key_reuses_the_unfinished_world_submission() {
    let inbox = Arc::new(TestInbox::default());
    let api = ComposerApi::new(AppState::default()).with_inbox(inbox.clone());
    let first = api
        .commit_composition(Request::new(request(&api).await))
        .await
        .unwrap()
        .into_inner();
    let mut second_request = request(&api).await;
    second_request.request_key = "another-window".into();
    let second = api
        .commit_composition(Request::new(second_request))
        .await
        .unwrap()
        .into_inner();
    assert!(second.replayed);
    assert_eq!(first.submission_id, second.submission_id);
    assert_eq!(inbox.rows.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn status_reports_only_real_observations_and_is_scoped_to_the_space() {
    let inbox = Arc::new(TestInbox::default());
    let id = uuid::Uuid::new_v4();
    *inbox.observation.lock().unwrap() = Some(SubmissionStatus {
        submission_id: id,
        status: "pending".into(),
        profile: "valle".into(),
        author_plane: "system".into(),
        tenant_id: Some("sec-research".into()),
        submitted_by: "vapi-composer".into(),
        source_digest: "digest".into(),
        manifest_digest: None,
        diagnostics: None,
        created_at: std::time::SystemTime::now().into(),
        claimed_at: None,
        completed_at: None,
        deployments: vec![],
    });
    let api = ComposerApi::new(AppState::default()).with_inbox(inbox);
    let request = GetCompositionSubmissionRequest {
        space_id: "sec-research".into(),
        submission_id: id.to_string(),
    };
    let status = api
        .get_composition_submission(Request::new(request.clone()))
        .await
        .unwrap()
        .into_inner();
    assert_eq!(status.status, "pending");
    assert!(status.deployments.is_empty());
    assert_eq!(
        api.get_composition_submission(Request::new(GetCompositionSubmissionRequest {
            space_id: "other-space".into(),
            ..request
        }))
        .await
        .unwrap_err()
        .code(),
        Code::NotFound
    );
}

#[test]
fn omitted_sole_output_port_has_identical_meaning_and_terminal_outputs_survive() {
    let composition = complete_composition();
    let explicit = super::lower::lower(&composition).unwrap();
    let mut implicit = composition.clone();
    implicit.links[0].from_port.clear();
    assert_eq!(
        explicit.source,
        super::lower::lower(&implicit).unwrap().source
    );
    assert!(explicit.source.contains("sec-filings-request"));
    // Declared contracts, connected or not, rather than invented names.
    assert!(explicit.source.contains("writes: [document.text, financial.records]"));
    assert!(!explicit.source.contains("extract-10-k-records"));
}

#[test]
fn connected_service_and_systems_pass_real_runner_validation() {
    let mut composition = complete_composition();
    let mut indexer = composition.symbols[1].clone();
    indexer.id = "idx".into();
    indexer.label = "Index".into();
    indexer.kind = crate::proto::SymbolKind::Indexer as i32;
    indexer.catalog_ref = "catalog/text-indexer".into();
    let mut service = indexer.clone();
    service.id = "search".into();
    service.label = "Search service".into();
    service.kind = crate::proto::SymbolKind::Service as i32;
    service.catalog_ref = "catalog/tantivy".into();
    composition.symbols.extend([indexer, service]);
    composition.links.extend([
        crate::proto::Link {
            id: "text".into(),
            from_symbol_id: "sym_b".into(),
            to_symbol_id: "idx".into(),
            from_port: "text".into(),
            to_port: "text".into(),
        },
        crate::proto::Link {
            id: "index".into(),
            from_symbol_id: "idx".into(),
            to_symbol_id: "search".into(),
            from_port: "index".into(),
            to_port: "index".into(),
        },
    ]);
    let plan = resolve(&composition);
    assert!(plan.deployable, "{:?}", plan.diagnostics);
    assert!(plan.units.iter().any(|unit| unit.resident));
}
