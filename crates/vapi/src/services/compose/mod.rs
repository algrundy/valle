//! `ComposerService`: the authoring half of the builder.
//!
//! `BuildService` renders worlds that already exist. This service accepts
//! worlds that do not exist yet — a composition the person drew — and is the
// only place in the system where a drawing becomes source.
//!
//! Lowering lives entirely here, on purpose. The client sends symbols and
//! links and never learns what they compile into; if the language changes
//! shape tomorrow, no part of the frontend has to know. Everything below is
//! reversible from the composition alone, so the same drawing always lowers
//! to the same source, and the same source always digests the same way.

mod aux;
mod feedback;
mod lower;
mod manifest;
mod proto;
pub mod store;
pub(crate) mod submissions;

#[cfg(test)]
mod handoff_test;
#[cfg(test)]
mod revision_tests;
#[cfg(test)]
mod store_db_tests;
#[cfg(test)]
mod submission_tests;
#[cfg(test)]
mod tests;
mod validation;

use std::sync::Arc;

use anyhow::Result;
use tonic::{Request, Response, Status};

use crate::services::compose::aux::{now, with_diagnostic};
use crate::services::compose::manifest::resolve_with_components;
use crate::services::compose::store::{
    CompositionStore, MemoryCompositionStore, SaveResult, StoredRevision, content_digest,
    validate_ids,
};
use crate::services::compose::submissions::source_proto;
use crate::{
    AppState, catalog,
    proto::{
        Catalog, CatalogEntry, CommitCompositionRequest, CommitIntent, CommitReceipt,
        CompositionDocument, CompositionPlan, GetCatalogRequest, ListDeployedSystemsRequest,
        ListDeployedSystemsResponse, LoadCompositionRequest, PlanCompositionRequest,
        SaveCompositionRequest, SaveCompositionResponse, composer_service_server::ComposerService,
    },
    vgate::{ComponentMap, VgateClient},
};

/// Drafts live in a [`CompositionStore`]: PostgreSQL when Vapi has
/// `VAPI_DATABASE_URL`, memory otherwise. Deployment submissions and
/// idempotency live in Valled's PostgreSQL inbox.
#[derive(Clone)]
pub struct ComposerApi {
    #[allow(dead_code)]
    pub state: AppState,
    store: Arc<dyn CompositionStore>,
    inbox: Option<Arc<dyn submissions::SubmissionInbox>>,
    vgate: Option<Arc<VgateClient>>,
}

impl ComposerApi {
    pub fn new(state: AppState) -> Self {
        Self {
            state,
            store: Arc::new(MemoryCompositionStore::default()),
            inbox: None,
            vgate: None,
        }
    }

    pub fn with_store(mut self, store: Arc<dyn CompositionStore>) -> Self {
        self.store = store;
        self
    }

    /// The most recent submitted revision, when deployment is configured.
    async fn deployed_source(
        &self,
        space_id: &str,
        composition_id: &str,
    ) -> Result<Option<valled::proto::domain::CompositionSource>, Status> {
        match &self.inbox {
            Some(inbox) => {
                inbox
                    .latest_composition_source(space_id, composition_id)
                    .await
            }
            None => Ok(None),
        }
    }

    async fn document(&self, stored: StoredRevision) -> Result<CompositionDocument, Status> {
        let deployed = self
            .deployed_source(
                &stored.composition.space_id,
                &stored.composition.composition_id,
            )
            .await?;
        Ok(CompositionDocument {
            composition: Some(stored.composition),
            layout: Some(stored.layout),
            revision: stored.revision,
            updated_at: Some(stored.saved_at),
            deployed_composition_digest: deployed
                .as_ref()
                .map(|source| source.composition_digest.clone())
                .unwrap_or_default(),
            content_digest: stored.content_digest,
            deployed_revision: deployed
                .map(|source| source.revision as u64)
                .unwrap_or_default(),
            latest_revision: stored.latest_revision,
        })
    }

    pub fn with_vgate(mut self, vgate: Arc<VgateClient>) -> Self {
        self.vgate = Some(vgate);
        self
    }

    async fn component_map(&self) -> Result<ComponentMap, Status> {
        if let Some(vgate) = &self.vgate {
            return vgate.get_component_map().await.map_err(|error| {
                tracing::error!(error = ?error, "could not load VGate component map");
                Status::unavailable("The component catalog is temporarily unavailable.")
            });
        }
        #[cfg(test)]
        {
            return Ok(catalog::test_component_map());
        }
        #[cfg(not(test))]
        Err(Status::failed_precondition(
            "VGate is not configured for the component catalog.",
        ))
    }

    pub fn with_inbox(mut self, inbox: Arc<dyn submissions::SubmissionInbox>) -> Self {
        self.inbox = Some(inbox);
        self
    }

    fn inbox(&self) -> Result<&dyn submissions::SubmissionInbox, Status> {
        self.inbox.as_deref().ok_or_else(|| Status::failed_precondition(
            "Deployment is not configured: set VAPI_DATABASE_URL to Valled's database and restart Vapi.",
        ))
    }
}

#[tonic::async_trait]
impl ComposerService for ComposerApi {
    async fn get_catalog(
        &self,
        _request: Request<GetCatalogRequest>,
    ) -> Result<Response<Catalog>, Status> {
        let components = self.component_map().await?;
        let entries: Vec<CatalogEntry> = catalog::entries(&components);
        Ok(Response::new(Catalog {
            catalog_digest: catalog::digest_with_components(&components),
            entries,
        }))
    }

    async fn load_composition(
        &self,
        request: Request<LoadCompositionRequest>,
    ) -> Result<Response<CompositionDocument>, Status> {
        let request = request.into_inner();
        validate_ids(&request.space_id, &request.composition_id)?;
        let revision = (request.revision != 0).then_some(request.revision);
        let stored = self
            .store
            .load(&request.space_id, &request.composition_id, revision)
            .await?
            .ok_or_else(|| match revision {
                Some(revision) => Status::not_found(format!(
                    "composition `{}` has no revision {revision}",
                    request.composition_id
                )),
                None => Status::not_found(format!("no composition `{}`", request.composition_id)),
            })?;
        Ok(Response::new(self.document(stored).await?))
    }

    async fn save_composition(
        &self,
        request: Request<SaveCompositionRequest>,
    ) -> Result<Response<SaveCompositionResponse>, Status> {
        let request = request.into_inner();
        let composition = request
            .composition
            .ok_or_else(|| Status::invalid_argument("a save needs a composition"))?;
        let layout = request.layout.unwrap_or_default();

        // Optimistic concurrency. Refusing here is the whole point: a builder
        // that silently overwrites someone else's draft is worse than one
        // that makes you look at what changed.
        match self
            .store
            .save(&composition, &layout, request.base_revision)
            .await?
        {
            SaveResult::Saved {
                revision,
                content_digest,
                saved_at,
            } => Ok(Response::new(SaveCompositionResponse {
                revision,
                updated_at: Some(saved_at),
                conflict: false,
                current: None,
                content_digest,
            })),
            SaveResult::Conflict { current } => {
                let current = match current {
                    Some(stored) => Some(self.document(stored).await?),
                    None => None,
                };
                Ok(Response::new(SaveCompositionResponse {
                    revision: current.as_ref().map_or(0, |document| document.revision),
                    updated_at: None,
                    conflict: true,
                    current,
                    content_digest: String::new(),
                }))
            }
        }
    }

    async fn plan_composition(
        &self,
        request: Request<PlanCompositionRequest>,
    ) -> Result<Response<CompositionPlan>, Status> {
        let composition = request
            .into_inner()
            .composition
            .ok_or_else(|| Status::invalid_argument("a plan needs a composition"))?;
        let components = self.component_map().await?;
        Ok(Response::new(resolve_with_components(
            &composition,
            &components,
        )))
    }

    async fn commit_composition(
        &self,
        request: Request<CommitCompositionRequest>,
    ) -> Result<Response<CommitReceipt>, Status> {
        let request = request.into_inner();

        if request.request_key.trim().is_empty() || request.request_key.len() > 200 {
            return Err(Status::invalid_argument(
                "a commit needs a request key of 1–200 bytes",
            ));
        }
        if CommitIntent::try_from(request.intent).ok() != Some(CommitIntent::Deploy) {
            return Err(Status::unimplemented(
                "Only Deploy is wired to Valled from the composer; use Valled for retirement.",
            ));
        }

        // Deployment names a saved revision and deploys the server's copy of
        // it. Whatever the request carries is at most a cross-check.
        validate_ids(&request.space_id, &request.composition_id)?;
        if request.revision == 0 {
            return Err(Status::failed_precondition(
                "Save this composition before deploying it; deployment names a saved revision.",
            ));
        }
        let stored = self
            .store
            .load(
                &request.space_id,
                &request.composition_id,
                Some(request.revision),
            )
            .await?
            .ok_or_else(|| {
                Status::not_found(format!(
                    "composition `{}` has no revision {}",
                    request.composition_id, request.revision
                ))
            })?;
        let composition = stored.composition;

        let components = self.component_map().await?;
        let plan = resolve_with_components(&composition, &components);

        if let Some(sent) = &request.composition
            && content_digest(sent) != stored.content_digest
        {
            return Ok(Response::new(CommitReceipt {
                accepted: false,
                plan: Some(with_diagnostic(
                    plan,
                    "unsaved_changes",
                    "The drawing differs from the revision being deployed.",
                    "Save, then deploy the new revision.",
                )),
                ..Default::default()
            }));
        }

        // The client commits the digest it previewed, or nothing. This is
        // what makes "Validate then Deploy" a guarantee rather than a habit.
        if request.expected_composition_digest.is_empty()
            || request.expected_composition_digest != plan.composition_digest
        {
            return Ok(Response::new(CommitReceipt {
                accepted: false,
                plan: Some(with_diagnostic(
                    plan,
                    "digest_mismatch",
                    "This composition changed since it was validated.",
                    "Validate again before deploying.",
                )),
                ..Default::default()
            }));
        }

        if !plan.deployable {
            return Ok(Response::new(CommitReceipt {
                accepted: false,
                plan: Some(plan),
                ..Default::default()
            }));
        }

        let lowered = lower::lower_with_components(&composition, &components)
            .map_err(|_| Status::internal("validated composition could not be lowered"))?;
        let source =
            valled::cli::submit::validate_source("Vux composition", lowered.source.as_bytes())
                .map_err(|error| Status::invalid_argument(error.to_string()))?;
        // The database owns idempotency across retries AND Vapi restarts.
        // Length framing avoids ambiguous space/composition separators.
        let namespace = format!(
            "{}:{}{}:{}",
            composition.space_id.len(),
            composition.space_id,
            composition.composition_id.len(),
            composition.composition_id
        );
        let origin = valled::proto::domain::CompositionSource {
            space_id: composition.space_id.clone(),
            composition_id: composition.composition_id.clone(),
            revision: stored.revision as i64,
            content_digest: stored.content_digest.clone(),
            composition_digest: plan.composition_digest.clone(),
            world_id: lowered.world_id.clone(),
            catalog_digest: plan.catalog_digest.clone(),
        };
        let inbox = self.inbox()?;
        let submitted = inbox
            .submit_composition(
                &valled::proto::domain::NewSubmission {
                    id: uuid::Uuid::new_v4(),
                    source: source.source,
                    source_digest: source.source_digest,
                    profile: "valle".into(),
                    author_plane: "system".into(),
                    tenant_id: Some(composition.space_id),
                    submitted_by: "vapi-composer".into(),
                    idempotency_key: format!(
                        "{}:{}",
                        blake3::hash(namespace.as_bytes()).to_hex(),
                        request.request_key
                    ),
                },
                &lowered.world_id,
                &blake3::hash(namespace.as_bytes()).to_hex().to_string(),
                &origin,
            )
            .await?;
        let replayed = submitted.outcome == valled::proto::domain::SubmissionOutcome::Replayed;
        // A replay answers with the revision the original submission came
        // from, which is what is actually deploying.
        let recorded = if replayed {
            inbox.composition_source(submitted.submission_id).await?
        } else {
            Some(origin)
        };

        Ok(Response::new(CommitReceipt {
            accepted: true,
            plan: Some(plan),
            accepted_at: Some(now()),
            replayed,
            submission_id: submitted.submission_id.to_string(),
            submission_status: submitted.status,
            source: recorded.as_ref().map(source_proto),
            ..Default::default()
        }))
    }

    async fn get_composition_submission(
        &self,
        request: Request<crate::proto::GetCompositionSubmissionRequest>,
    ) -> Result<Response<crate::proto::CompositionSubmission>, Status> {
        let request = request.into_inner();
        let id = uuid::Uuid::parse_str(&request.submission_id)
            .map_err(|_| Status::invalid_argument("invalid submission id"))?;
        let inbox = self.inbox()?;
        let status = inbox
            .status(id)
            .await?
            .filter(|row| {
                row.tenant_id.as_deref() == Some(request.space_id.as_str())
                    && row.submitted_by == "vapi-composer"
            })
            .ok_or_else(|| Status::not_found("composition submission not found in this space"))?;
        let source = inbox
            .composition_source(id)
            .await?
            .map(|source| source_proto(&source));
        Ok(Response::new(crate::proto::CompositionSubmission {
            source: source.clone(),
            submission_id: status.submission_id.to_string(),
            status: status.status,
            source_digest: status.source_digest.clone(),
            diagnostic: status
                .diagnostics
                .as_ref()
                .and_then(|value| value.get("message"))
                .and_then(|value| value.as_str())
                .unwrap_or_default()
                .into(),
            deployments: submissions::latest_deployments(status.deployments)
                .into_iter()
                .map(|deployment| crate::proto::CompositionDeployment {
                    deployment_id: deployment.deployment_id.to_string(),
                    world_id: deployment.system_id,
                    status: deployment.status,
                    revision: deployment.revision as u64,
                    rollback_of: deployment
                        .rollback_of
                        .map(|id| id.to_string())
                        .unwrap_or_default(),
                    runners: deployment
                        .runners
                        .into_iter()
                        .map(|runner| crate::proto::CompositionRunner {
                            runner_id: runner.runner_id,
                            lane: runner.runner_kind,
                            status: runner.status,
                            last_error: runner.last_error.unwrap_or_default(),
                        })
                        .collect(),
                    activation_state: String::new(),
                    source_digest: status.source_digest.clone(),
                    source: source.clone(),
                })
                .collect(),
        }))
    }

    async fn list_deployed_systems(
        &self,
        request: Request<ListDeployedSystemsRequest>,
    ) -> Result<Response<ListDeployedSystemsResponse>, Status> {
        let space_id = request.into_inner().space_id;
        if space_id.trim().is_empty() {
            return Err(Status::invalid_argument("a space id is required"));
        }
        let deployments = self
            .inbox()?
            .running_deployments(&space_id)
            .await?
            .into_iter()
            .map(|row| crate::proto::CompositionDeployment {
                deployment_id: row.deployment.deployment_id.to_string(),
                world_id: row.deployment.system_id,
                status: row.deployment.status,
                revision: row.deployment.revision as u64,
                rollback_of: row
                    .deployment
                    .rollback_of
                    .map(|id| id.to_string())
                    .unwrap_or_default(),
                activation_state: row.activation_state,
                source_digest: row.source_digest,
                source: row.composition.as_ref().map(source_proto),
                runners: row
                    .deployment
                    .runners
                    .into_iter()
                    .map(|runner| crate::proto::CompositionRunner {
                        runner_id: runner.runner_id,
                        lane: runner.runner_kind,
                        status: runner.status,
                        last_error: runner.last_error.unwrap_or_default(),
                    })
                    .collect(),
            })
            .collect();
        Ok(Response::new(ListDeployedSystemsResponse { deployments }))
    }
}
