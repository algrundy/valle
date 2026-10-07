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
pub(crate) mod submissions;

#[cfg(test)]
mod handoff_test;
#[cfg(test)]
mod submission_tests;
#[cfg(test)]
mod tests;
mod validation;

use std::collections::HashMap;
use std::sync::Arc;

use anyhow::Result;
use tokio::sync::RwLock;
use tonic::{Request, Response, Status};

use crate::services::compose::aux::{document_key, now, with_diagnostic};
use crate::services::compose::manifest::resolve_with_components;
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

/// Drafts remain in-memory. Deployment submissions and idempotency live in
/// Valled's PostgreSQL inbox, never in this store.
#[derive(Default)]
pub struct ComposerStore {
    documents: RwLock<HashMap<String, CompositionDocument>>,
}

#[derive(Clone)]
pub struct ComposerApi {
    #[allow(dead_code)]
    pub state: AppState,
    pub store: Arc<ComposerStore>,
    inbox: Option<Arc<dyn submissions::SubmissionInbox>>,
    vgate: Option<Arc<VgateClient>>,
}

impl ComposerApi {
    pub fn new(state: AppState) -> Self {
        Self {
            state,
            store: Arc::new(ComposerStore::default()),
            inbox: None,
            vgate: None,
        }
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
        let key = document_key(&request.space_id, &request.composition_id);
        let documents = self.store.documents.read().await;
        documents
            .get(&key)
            .cloned()
            .map(Response::new)
            .ok_or_else(|| {
                Status::not_found(format!("no composition `{}`", request.composition_id))
            })
    }

    async fn save_composition(
        &self,
        request: Request<SaveCompositionRequest>,
    ) -> Result<Response<SaveCompositionResponse>, Status> {
        let request = request.into_inner();
        let composition = request
            .composition
            .ok_or_else(|| Status::invalid_argument("a save needs a composition"))?;
        let key = document_key(&composition.space_id, &composition.composition_id);

        let mut documents = self.store.documents.write().await;
        let existing = documents.get(&key);
        let current_revision = existing.map(|document| document.revision).unwrap_or(0);

        // Optimistic concurrency. Refusing here is the whole point: a builder
        // that silently overwrites someone else's draft is worse than one
        // that makes you look at what changed.
        if request.base_revision != current_revision {
            return Ok(Response::new(SaveCompositionResponse {
                revision: current_revision,
                updated_at: None,
                conflict: true,
                current: existing.cloned(),
            }));
        }

        let revision = current_revision + 1;
        let updated_at = Some(now());
        let document = CompositionDocument {
            composition: Some(composition),
            layout: request.layout,
            revision,
            updated_at: updated_at.clone(),
            deployed_composition_digest: existing
                .map(|document| document.deployed_composition_digest.clone())
                .unwrap_or_default(),
        };
        documents.insert(key, document);

        Ok(Response::new(SaveCompositionResponse {
            revision,
            updated_at,
            conflict: false,
            current: None,
        }))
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
        let composition = request
            .composition
            .ok_or_else(|| Status::invalid_argument("a commit needs a composition"))?;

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

        let components = self.component_map().await?;
        let plan = resolve_with_components(&composition, &components);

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
        let submitted = self
            .inbox()?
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
            )
            .await?;

        Ok(Response::new(CommitReceipt {
            accepted: true,
            plan: Some(plan),
            accepted_at: Some(now()),
            replayed: submitted.outcome == valled::proto::domain::SubmissionOutcome::Replayed,
            submission_id: submitted.submission_id.to_string(),
            submission_status: submitted.status,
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
        let status = self
            .inbox()?
            .status(id)
            .await?
            .filter(|row| {
                row.tenant_id.as_deref() == Some(request.space_id.as_str())
                    && row.submitted_by == "vapi-composer"
            })
            .ok_or_else(|| Status::not_found("composition submission not found in this space"))?;
        Ok(Response::new(crate::proto::CompositionSubmission {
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
