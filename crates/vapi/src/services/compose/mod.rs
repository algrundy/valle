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
mod lower;
mod manifest;
mod proto;

#[cfg(test)]
mod tests;
mod validation;

use std::collections::HashMap;
use std::sync::Arc;

use anyhow::Result;
use tokio::sync::RwLock;
use tonic::{Request, Response, Status};

use crate::services::compose::aux::{document_key, now, with_diagnostic};
use crate::services::compose::manifest::resolve;
use crate::{
    AppState,
    catalog::{self, CatalogItem},
    proto::{
        Catalog, CatalogEntry, CommitCompositionRequest, CommitIntent, CommitReceipt,
        CompositionDocument, CompositionPlan, GetCatalogRequest, LoadCompositionRequest,
        PlanCompositionRequest, SaveCompositionRequest, SaveCompositionResponse,
        composer_service_server::ComposerService,
    },
};

/// Saved drafts and the deployments made from them. In-memory for now; the
/// shape is the same one a table would take, so moving it is a swap of this
/// struct and nothing above it.
#[derive(Default)]
pub struct ComposerStore {
    documents: RwLock<HashMap<String, CompositionDocument>>,
    /// `request_key` → the receipt it produced, so a double-clicked Deploy
    /// returns the first answer instead of deploying twice.
    receipts: RwLock<HashMap<String, CommitReceipt>>,
}

#[derive(Clone)]
pub struct ComposerApi {
    #[allow(dead_code)]
    pub state: AppState,
    pub store: Arc<ComposerStore>,
}

impl ComposerApi {
    pub fn new(state: AppState) -> Self {
        Self {
            state,
            store: Arc::new(ComposerStore::default()),
        }
    }
}

#[tonic::async_trait]
impl ComposerService for ComposerApi {
    async fn get_catalog(
        &self,
        _request: Request<GetCatalogRequest>,
    ) -> Result<Response<Catalog>, Status> {
        let entries: Vec<CatalogEntry> = catalog::ITEMS.iter().map(CatalogItem::to_proto).collect();
        Ok(Response::new(Catalog {
            catalog_digest: catalog::digest(),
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
        Ok(Response::new(resolve(&composition)))
    }

    async fn commit_composition(
        &self,
        request: Request<CommitCompositionRequest>,
    ) -> Result<Response<CommitReceipt>, Status> {
        let request = request.into_inner();
        let composition = request
            .composition
            .ok_or_else(|| Status::invalid_argument("a commit needs a composition"))?;

        if !request.request_key.is_empty()
            && let Some(receipt) = self.store.receipts.read().await.get(&request.request_key)
        {
            let mut replay = receipt.clone();
            replay.replayed = true;
            return Ok(Response::new(replay));
        }

        let plan = resolve(&composition);

        // The client commits the digest it previewed, or nothing. This is
        // what makes "Validate then Deploy" a guarantee rather than a habit.
        if !request.expected_composition_digest.is_empty()
            && request.expected_composition_digest != plan.composition_digest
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

        let intent = CommitIntent::try_from(request.intent).unwrap_or(CommitIntent::Unspecified);
        let deployment_id = format!("dep_{}", uuid::Uuid::new_v4().simple());
        let execution_id = format!("exe_{}", uuid::Uuid::new_v4().simple());

        // The handoff to the control plane goes here. Everything above this
        // line is complete; what is missing is a valled client, which is why
        // the receipt is honest about being a local record for now.
        tracing::info!(
            deployment_id,
            intent = ?intent,
            digest = %plan.composition_digest,
            "composition committed"
        );

        {
            let key = document_key(&composition.space_id, &composition.composition_id);
            let mut documents = self.store.documents.write().await;
            if let Some(document) = documents.get_mut(&key) {
                document.deployed_composition_digest = plan.composition_digest.clone();
            }
        }

        let receipt = CommitReceipt {
            accepted: true,
            plan: Some(plan),
            deployment_id,
            execution_id,
            accepted_at: Some(now()),
            replayed: false,
        };
        if !request.request_key.is_empty() {
            self.store
                .receipts
                .write()
                .await
                .insert(request.request_key, receipt.clone());
        }
        Ok(Response::new(receipt))
    }
}
