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
pub(crate) use lower::lower_with_components;
mod manifest;
mod proto;
pub mod store;
pub(crate) mod submissions;

#[cfg(test)]
mod config_roundtrip_tests;
#[cfg(test)]
mod handoff_test;
#[cfg(test)]
mod revision_tests;
#[cfg(test)]
mod store_db_tests;
#[cfg(test)]
mod submission_tests;
pub(crate) mod templates;
pub(crate) mod targets;
#[cfg(test)]
mod template_tests;
#[cfg(test)]
mod page_index_tests;
#[cfg(test)]
mod tests;
mod validation;

use std::sync::Arc;

use anyhow::Result;
use tonic::{Request, Response, Status};

use crate::services::compose::aux::{now, with_diagnostic};
use crate::services::compose::manifest::{NativeSchemas, resolve_with_schemas};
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
    catalog::ComponentMap,
    packs::PackRegistry,
    vgate::VgateClient,
};
use valled::deploy::schemas::{NoSchemas, SchemaSource};

/// Drafts live in a [`CompositionStore`]: PostgreSQL when Vapi has
/// `VAPI_DATABASE_URL`, memory otherwise. Deployment submissions and
/// idempotency live in Valled's PostgreSQL inbox.
#[derive(Clone)]
pub struct ComposerApi {
    #[allow(dead_code)]
    pub state: AppState,
    store: Arc<dyn CompositionStore>,
    inbox: Option<Arc<dyn submissions::SubmissionInbox>>,
    allow_retirement: bool,
    vgate: Option<Arc<VgateClient>>,
    packs: Arc<PackRegistry>,
    schemas: Arc<dyn SchemaSource>,
}

impl ComposerApi {
    pub fn new(state: AppState) -> Self {
        Self {
            state,
            store: Arc::new(MemoryCompositionStore::default()),
            inbox: None,
            allow_retirement: false,
            vgate: None,
            packs: Arc::new(PackRegistry::default()),
            schemas: Arc::new(NoSchemas),
        }
    }

    /// Installs the assembled packs; their native services join the catalog.
    pub fn with_packs(mut self, packs: Arc<PackRegistry>) -> Self {
        self.packs = packs;
        self
    }

    /// Where pinned native-service configuration schemas are read from.
    pub fn with_schema_source(mut self, schemas: Arc<dyn SchemaSource>) -> Self {
        self.schemas = schemas;
        self
    }

    pub fn packs(&self) -> &PackRegistry {
        &self.packs
    }

    pub(crate) fn store(&self) -> &dyn CompositionStore {
        self.store.as_ref()
    }

    fn template(
        &self,
        pack_id: &str,
        template_id: &str,
    ) -> Result<&valle_core::packs::BlueprintTemplate, Status> {
        self.packs.template(pack_id, template_id).ok_or_else(|| {
            Status::not_found(format!("no template `{template_id}` in pack `{pack_id}`"))
        })
    }

    /// Fetches, verifies, and compiles the schema of every native service the
    /// composition installs. Failures are kept per service so planning can
    /// report them on the symbols they affect.
    async fn native_schemas(
        &self,
        composition: &crate::proto::Composition,
        components: &ComponentMap,
    ) -> NativeSchemas {
        let mut schemas = NativeSchemas::new();
        for symbol in &composition.symbols {
            let Some(descriptor) =
                catalog::find(&symbol.catalog_ref, components).and_then(|release| release.native())
            else {
                continue;
            };
            let id = descriptor.service_id.as_str().to_owned();
            if schemas.contains_key(&id) {
                continue;
            }
            let reference = &descriptor.configuration_schema;
            let compiled = match self.schemas.fetch(reference).await {
                Ok(bytes) => valle_core::config_schema::ConfigurationSchema::from_pinned_bytes(
                    reference, &bytes,
                )
                .map(Arc::new)
                .map_err(|error| error.to_string()),
                Err(error) => {
                    tracing::warn!(service = %id, error = ?error, "could not fetch configuration schema");
                    Err("the pinned schema could not be read".to_owned())
                }
            };
            schemas.insert(id, compiled);
        }
        schemas
    }

    async fn plan(
        &self,
        composition: &crate::proto::Composition,
        components: &ComponentMap,
    ) -> CompositionPlan {
        let schemas = self.native_schemas(composition, components).await;
        resolve_with_schemas(composition, components, &schemas)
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

    /// VGate's current Wasm releases plus the native services the loaded
    /// packs registered.
    pub(crate) async fn component_map(&self) -> Result<ComponentMap, Status> {
        let mut components = self.vgate_components().await?;
        for (id, release) in self.packs.native_releases() {
            components
                .entry(id.clone())
                .or_insert_with(|| release.clone());
        }
        Ok(components)
    }

    async fn vgate_components(&self) -> Result<ComponentMap, Status> {
        if let Some(vgate) = &self.vgate {
            return vgate
                .get_component_map()
                .await
                .map(catalog::components)
                .map_err(|error| {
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

    pub fn with_local_retirement(mut self, enabled: bool) -> Self {
        self.allow_retirement = enabled;
        self
    }

    pub fn with_inbox(mut self, inbox: Arc<dyn submissions::SubmissionInbox>) -> Self {
        self.inbox = Some(inbox);
        self
    }

    pub(crate) fn inbox(&self) -> Result<&dyn submissions::SubmissionInbox, Status> {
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
        Ok(Response::new(self.plan(&composition, &components).await))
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
        let plan = self.plan(&composition, &components).await;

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
                    ..Default::default()
                })
                .collect(),
        }))
    }

    async fn list_templates(
        &self,
        _request: Request<crate::proto::ListTemplatesRequest>,
    ) -> Result<Response<crate::proto::ListTemplatesResponse>, Status> {
        Ok(Response::new(crate::proto::ListTemplatesResponse {
            templates: self
                .packs
                .packs()
                .iter()
                .flat_map(|pack| {
                    pack.templates
                        .iter()
                        .map(|template| templates::summary(&pack.pack_id, template))
                })
                .collect(),
        }))
    }

    async fn apply_template(
        &self,
        request: Request<crate::proto::ApplyTemplateRequest>,
    ) -> Result<Response<crate::proto::ApplyTemplateResponse>, Status> {
        let request = request.into_inner();
        validate_ids(&request.space_id, &request.composition_id)?;
        let template = self.template(&request.pack_id, &request.template_id)?;
        let base = if request.base_revision == 0 {
            None
        } else {
            Some(
                self.store
                    .load(
                        &request.space_id,
                        &request.composition_id,
                        Some(request.base_revision),
                    )
                    .await?
                    .ok_or_else(|| {
                        Status::not_found(format!(
                            "composition `{}` has no revision {}",
                            request.composition_id, request.base_revision
                        ))
                    })?,
            )
        };
        let parameters = request
            .parameters
            .as_ref()
            .map(catalog::struct_to_json)
            .unwrap_or_default();
        let instance = template
            .instantiate(
                &parameters,
                base.as_ref()
                    .map(|stored| templates::instance_of(&stored.composition)),
            )
            .map_err(|error| Status::invalid_argument(error.to_string()))?;
        let components = self.component_map().await?;
        let composition = templates::composition_of(
            &instance,
            template,
            base.as_ref().map(|stored| &stored.composition),
            &components,
            &request.space_id,
            &request.composition_id,
            &request.title,
        );
        let layout = base
            .as_ref()
            .map(|stored| stored.layout.clone())
            .unwrap_or_default();
        let values = catalog::json_to_struct(&template.extract(&instance));
        match self
            .store
            .save(&composition, &layout, request.base_revision)
            .await?
        {
            SaveResult::Saved {
                revision,
                content_digest,
                ..
            } => Ok(Response::new(crate::proto::ApplyTemplateResponse {
                conflict: false,
                revision,
                content_digest,
                plan: Some(self.plan(&composition, &components).await),
                parameters: Some(values),
            })),
            SaveResult::Conflict { current } => {
                Ok(Response::new(crate::proto::ApplyTemplateResponse {
                    conflict: true,
                    revision: current.map(|stored| stored.revision).unwrap_or_default(),
                    ..Default::default()
                }))
            }
        }
    }

    async fn read_template_parameters(
        &self,
        request: Request<crate::proto::ReadTemplateParametersRequest>,
    ) -> Result<Response<crate::proto::ReadTemplateParametersResponse>, Status> {
        let request = request.into_inner();
        validate_ids(&request.space_id, &request.composition_id)?;
        let template = self.template(&request.pack_id, &request.template_id)?;
        let revision = (request.revision != 0).then_some(request.revision);
        let stored = self
            .store
            .load(&request.space_id, &request.composition_id, revision)
            .await?;
        let (found, revision, instance) = match &stored {
            Some(stored) => (
                true,
                stored.revision,
                templates::instance_of(&stored.composition),
            ),
            None => (false, 0, template.defaults()),
        };
        let values = template.extract(&instance);
        Ok(Response::new(crate::proto::ReadTemplateParametersResponse {
            found,
            revision,
            advanced_parameters: templates::advanced_parameters(template, &values),
            parameters: Some(catalog::json_to_struct(&values)),
        }))
    }

    async fn resolve_target_url(
        &self,
        request: Request<crate::proto::ResolveTargetUrlRequest>,
    ) -> Result<Response<crate::proto::ResolveTargetUrlResponse>, Status> {
        let request = request.into_inner();
        validate_ids(&request.space_id, "target-url")?;
        if request.url.len() > 2048 {
            return Err(Status::invalid_argument("The URL is longer than 2048 bytes"));
        }
        let Ok(path) = std::env::var(targets::CONNECTIONS_ENV) else {
            return Ok(Response::new(crate::proto::ResolveTargetUrlResponse {
                status: "unknown_host".into(),
                message: "This Valle has no target connections configured. An operator needs to add one before a pipeline can fetch a URL.".into(),
                ..Default::default()
            }));
        };
        let connections = targets::load(&path).map_err(|error| {
            tracing::warn!(%error, "target connections could not be loaded");
            Status::unavailable("Target connections could not be loaded")
        })?;
        Ok(Response::new(targets::resolve(&connections, &request.url)))
    }

    async fn list_composition_drafts(
        &self,
        request: Request<crate::proto::ListCompositionDraftsRequest>,
    ) -> Result<Response<crate::proto::ListCompositionDraftsResponse>, Status> {
        let space = request.into_inner().space_id;
        validate_ids(&space, "draft-list")?;
        let mut drafts = self.store.list(&space).await?;
        let truncated = drafts.len() > store::DRAFT_LIST_LIMIT;
        drafts.truncate(store::DRAFT_LIST_LIMIT);
        Ok(Response::new(crate::proto::ListCompositionDraftsResponse { drafts, truncated }))
    }

    async fn retire_deployment(
        &self,
        request: Request<crate::proto::RetireDeploymentRequest>,
    ) -> Result<Response<crate::proto::RetireDeploymentResponse>, Status> {
        if !self.allow_retirement {
            return Err(Status::permission_denied("Deployment retirement requires local operator mode"));
        }
        let request = request.into_inner();
        validate_ids(&request.space_id, &request.deployment_id)?;
        let id = uuid::Uuid::parse_str(&request.deployment_id)
            .map_err(|_| Status::invalid_argument("A valid deployment ID is required"))?;
        let status = self.inbox()?.retire_deployment(&request.space_id, id).await?
            .ok_or_else(|| Status::not_found("No deployment in this workspace has that ID"))?;
        Ok(Response::new(crate::proto::RetireDeploymentResponse { status }))
    }

    async fn list_deployed_systems(
        &self,
        request: Request<ListDeployedSystemsRequest>,
    ) -> Result<Response<ListDeployedSystemsResponse>, Status> {
        let space_id = request.into_inner().space_id;
        if space_id.trim().is_empty() {
            return Err(Status::invalid_argument("a space id is required"));
        }
        let inbox = self.inbox()?;
        let mut deployments: Vec<crate::proto::CompositionDeployment> = inbox
            .running_deployments(&space_id)
            .await?
            .into_iter()
            .map(|row| (row.retirable(chrono::Utc::now()), row))
            .map(|(retirable, row)| crate::proto::CompositionDeployment {
                deployment_id: row.deployment.deployment_id.to_string(),
                world_id: row.deployment.system_id,
                status: row.deployment.status,
                revision: row.deployment.revision as u64,
                rollback_of: row
                    .deployment
                    .rollback_of
                    .map(|id| id.to_string())
                    .unwrap_or_default(),
                can_retire: self.allow_retirement && retirable,
                activation_state: row.activation_state,
                source_digest: row.source_digest,
                routes: row.routes.into_iter().map(|(from, route)| crate::proto::CompositionDeploymentRoute {
                    id: route.route_id,
                    from_runner_id: from,
                    to_runner_id: route.target_tram_id,
                    contract: route.contract.as_str().to_owned(),
                    from_binding_id: route.source_binding_id,
                    to_binding_id: route.target_binding_id,
                }).collect(),
                activity: Some(crate::proto::DeploymentActivity {
                    admitted_jobs: row.admitted_jobs as u64,
                    last_admitted_at: row.last_admitted_at.map(|time| prost_types::Timestamp {
                        seconds: time.timestamp(), nanos: time.timestamp_subsec_nanos() as i32,
                    }),
                }),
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
                ..Default::default()
            })
            .collect();
        for deployment in &mut deployments {
            if deployment.activation_state != "active" {
                continue;
            }
            let Ok(id) = uuid::Uuid::parse_str(&deployment.deployment_id) else { continue };
            deployment.target = inbox.deployment_target(&space_id, &deployment.world_id, id).await?;
        }
        Ok(Response::new(ListDeployedSystemsResponse { deployments }))
    }
}
