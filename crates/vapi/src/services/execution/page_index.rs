//! Vapi's page-index consumer: the only path that writes the page index for a
//! completed extraction. Vroster queues one request per opted-in output in its
//! workflow outbox; this consumer verifies it against the deployment and the
//! digest-pinned objects, indexes it through the single in-process Tantivy
//! writer, and acknowledges only after the commit.

use std::time::Duration;

use async_nats::jetstream::{self, AckKind, consumer::pull};
use tokio_stream::StreamExt;
use sqlx::Row;
use tonic::{Code, Status};
use uuid::Uuid;
use valle_core::workflow::{
    PAGE_INDEX_STREAM, PAGE_INDEX_SUBJECT_WILDCARD, PageIndexRequest, page_index_subject,
};
use valled::proto::deploy::DeploymentPlan;

use super::{
    DOCUMENT_TEXT, ExecutionApi, MAX_DOCUMENT_TEXT_BYTES, MAX_TARGET_CAPTURE_BYTES,
    extracted_document, opted_in,
};
use crate::services::missions::typed_reference;

pub const PAGE_INDEX_CONSUMER: &str = "vapi-page-index";
const RETRY_DELAY: Duration = Duration::from_secs(5);
const MAX_REQUEST_BYTES: usize = 64 * 1024;

/// What one request wrote.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Indexed {
    pub workspace_id: String,
    pub filing_id: String,
    pub pages: usize,
}

/// Whether a failed request may succeed on redelivery. Everything else is a
/// property of the request itself and is terminated, not retried.
pub fn transient(status: &Status) -> bool {
    matches!(
        status.code(),
        Code::Unavailable | Code::Internal | Code::Unknown | Code::DeadlineExceeded | Code::Aborted
    )
}

impl ExecutionApi {
    /// Indexes one queued request. The workspace comes from the trusted
    /// deployment row, never from the request; the deployed plan must pin
    /// the producer's page text; and the capture must be the exact one whose
    /// body the extraction read.
    pub async fn index_request(&self, request: &PageIndexRequest) -> Result<Indexed, Status> {
        request
            .validate()
            .map_err(|error| Status::invalid_argument(error.to_string()))?;
        let pool = self
            .pool
            .as_ref()
            .ok_or_else(|| Status::failed_precondition("Local pipeline scheduling is not enabled"))?;
        let objects = self
            .objects
            .as_ref()
            .ok_or_else(|| Status::failed_precondition("Object storage is not configured"))?;
        let deployment_id = Uuid::parse_str(&request.deployment_id)
            .map_err(|_| Status::invalid_argument("A deployment ID is required"))?;

        let row = sqlx::query(
            "SELECT tenant_id, system_id, deployment_plan FROM system_deployments \
             WHERE id = $1 AND desired_state = 'running' \
               AND activation_state IN ('active', 'draining')",
        )
        .bind(deployment_id)
        .fetch_optional(pool)
        .await
        .map_err(|error| {
            tracing::warn!(%error, "could not read the deployment for page indexing");
            Status::unavailable("Could not read the deployment")
        })?
        .ok_or_else(|| Status::failed_precondition("The deployment is not running"))?;
        let corrupt = || Status::data_loss("The deployment record is invalid");
        let workspace_id: Option<String> = row.try_get("tenant_id").map_err(|_| corrupt())?;
        let world_id: String = row.try_get("system_id").map_err(|_| corrupt())?;
        let plan = row
            .try_get::<sqlx::types::Json<DeploymentPlan>, _>("deployment_plan")
            .map_err(|_| corrupt())?
            .0;
        let workspace_id = workspace_id
            .filter(|id| !id.is_empty())
            .ok_or_else(|| Status::failed_precondition("The deployment has no workspace"))?;
        if world_id != request.world_id || plan.deployment_id != deployment_id {
            return Err(Status::failed_precondition("The request names another deployment"));
        }
        if !opted_in(&plan, &request.pin.tram_id, &request.pin.binding_id) {
            return Err(Status::failed_precondition(
                "This deployment did not opt the output into page indexing",
            ));
        }

        let capture = request.capture.as_ref().ok_or_else(|| {
            Status::failed_precondition("The extraction has no upstream capture")
        })?;
        if capture.object.size_bytes() > MAX_TARGET_CAPTURE_BYTES {
            return Err(Status::resource_exhausted("The target capture is too large"));
        }
        if request.artifact.object.size_bytes() > MAX_DOCUMENT_TEXT_BYTES {
            return Err(Status::resource_exhausted("The extracted artifact is too large"));
        }
        let capture = objects.read_verified(&capture.object).await?;
        let bytes = objects.read_verified(&request.artifact.object).await?;
        let mut document = extracted_document(&bytes)?;
        document.artifact = Some(typed_reference(DOCUMENT_TEXT, &request.artifact.object));
        let (filing_id, pages) = self.index_verified(
            &workspace_id,
            &world_id,
            &request.execution_id,
            &document,
            &bytes,
            &capture,
        )?;
        Ok(Indexed {
            workspace_id,
            filing_id,
            pages,
        })
    }
}

/// The durable pull consumer on every deployment's page-index subject.
pub async fn ensure_consumer(
    js: &jetstream::Context,
) -> anyhow::Result<jetstream::consumer::Consumer<pull::Config>> {
    // Valled creates the same stream with the deployment topology; whichever
    // starts first creates it.
    let stream = js
        .get_or_create_stream(jetstream::stream::Config {
            name: PAGE_INDEX_STREAM.into(),
            subjects: vec![PAGE_INDEX_SUBJECT_WILDCARD.into()],
            retention: jetstream::stream::RetentionPolicy::Limits,
            discard: jetstream::stream::DiscardPolicy::New,
            ..Default::default()
        })
        .await?;
    Ok(stream
        .get_or_create_consumer(
            PAGE_INDEX_CONSUMER,
            pull::Config {
                durable_name: Some(PAGE_INDEX_CONSUMER.into()),
                filter_subject: PAGE_INDEX_SUBJECT_WILDCARD.into(),
                ack_policy: jetstream::consumer::AckPolicy::Explicit,
                ack_wait: Duration::from_secs(120),
                max_ack_pending: 16,
                ..Default::default()
            },
        )
        .await?)
}

/// What the consumer did with one message.
#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    Indexed(Indexed),
    Retry(String),
    Rejected(String),
}

/// Handles one delivered message. The caller acknowledges per the outcome.
pub async fn handle(api: &ExecutionApi, subject: &str, payload: &[u8]) -> Outcome {
    if payload.len() > MAX_REQUEST_BYTES {
        return Outcome::Rejected("page-index request is too large".into());
    }
    let request: PageIndexRequest = match serde_json::from_slice(payload) {
        Ok(request) => request,
        Err(error) => return Outcome::Rejected(format!("malformed page-index request: {error}")),
    };
    // The subject a request arrives on is the deployment Vroster pinned.
    if subject != page_index_subject(&request.deployment_id) {
        return Outcome::Rejected("page-index request arrived on another deployment's subject".into());
    }
    match api.index_request(&request).await {
        Ok(indexed) => Outcome::Indexed(indexed),
        Err(status) if transient(&status) => Outcome::Retry(status.message().to_owned()),
        Err(status) => Outcome::Rejected(status.message().to_owned()),
    }
}

/// Consumes page-index requests until the message stream ends.
pub async fn run(api: ExecutionApi, js: jetstream::Context) -> anyhow::Result<()> {
    let consumer = ensure_consumer(&js).await?;
    let mut messages = consumer.messages().await?;
    while let Some(message) = messages.next().await {
        let message = message.map_err(|error| anyhow::anyhow!("page-index delivery failed: {error}"))?;
        let outcome = handle(&api, message.subject.as_str(), &message.payload).await;
        let ack = match &outcome {
            // Only now is the index commit durable.
            Outcome::Indexed(indexed) => {
                tracing::info!(
                    workspace = %indexed.workspace_id,
                    filing = %indexed.filing_id,
                    pages = indexed.pages,
                    "indexed extracted pages"
                );
                message.double_ack().await
            }
            Outcome::Retry(reason) => {
                tracing::warn!(%reason, "page indexing will retry");
                message.ack_with(AckKind::Nak(Some(RETRY_DELAY))).await
            }
            Outcome::Rejected(reason) => {
                tracing::warn!(%reason, "page-index request rejected");
                message.ack_with(AckKind::Term).await
            }
        };
        ack.map_err(|error| anyhow::anyhow!("page-index acknowledgement failed: {error}"))?;
    }
    Ok(())
}

/// Keeps the consumer running across broker restarts.
pub async fn supervise(api: ExecutionApi, nats_url: String) {
    loop {
        let outcome = async {
            let client = async_nats::connect(&nats_url).await?;
            run(api.clone(), jetstream::new(client)).await
        }
        .await;
        if let Err(error) = outcome {
            tracing::warn!(%error, "page-index consumer stopped; restarting");
        }
        tokio::time::sleep(RETRY_DELAY).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use valle_core::{
        components::ContractId,
        jobs::TypedObjectRef,
        objects::{ContentDigest, ObjectRef},
        workflow::PageIndexPin,
    };

    fn request(deployment_id: &str) -> PageIndexRequest {
        PageIndexRequest {
            schema_version: 1,
            request_id: "index-1".into(),
            deployment_id: deployment_id.into(),
            world_id: "texas-filing".into(),
            pin: PageIndexPin {
                binding_id: "vextract".into(),
                tram_id: "vextract".into(),
                contract: ContractId::declared(DOCUMENT_TEXT).unwrap(),
            },
            source_job_id: "extract-job".into(),
            output_index: 0,
            execution_id: "execution-1".into(),
            trace_id: "trace-1".into(),
            artifact: TypedObjectRef {
                contract: ContractId::declared(DOCUMENT_TEXT).unwrap(),
                object: ObjectRef::immutable(
                    "primary",
                    "valle-evidence",
                    "document-text/t.json",
                    ContentDigest::blake3("e".repeat(64)).unwrap(),
                    10,
                    "application/json",
                )
                .unwrap(),
            },
            upstream: None,
            capture: None,
        }
    }

    #[tokio::test]
    async fn a_request_is_bound_to_its_deployment_subject() {
        let api = ExecutionApi::default();
        let deployment = Uuid::new_v4().to_string();
        let payload = serde_json::to_vec(&request(&deployment)).unwrap();
        let other = page_index_subject(&Uuid::new_v4().to_string());
        assert!(matches!(
            handle(&api, &other, &payload).await,
            Outcome::Rejected(reason) if reason.contains("another deployment")
        ));
        assert!(matches!(
            handle(&api, &page_index_subject(&deployment), b"{").await,
            Outcome::Rejected(reason) if reason.contains("malformed")
        ));
    }

    #[tokio::test]
    async fn an_unreachable_database_is_retried_not_dropped() {
        // Nothing listens on port 1: the deployment read fails transiently.
        let pool = sqlx::postgres::PgPoolOptions::new()
            .acquire_timeout(Duration::from_millis(200))
            .connect_lazy("postgres://valle@127.0.0.1:1/valle")
            .unwrap();
        let api = ExecutionApi::default()
            .with_pool(pool)
            .with_objects(std::sync::Arc::new(
                crate::services::MinioBuckets::for_tests(),
            ));
        let deployment = Uuid::new_v4().to_string();
        let payload = serde_json::to_vec(&request(&deployment)).unwrap();
        assert!(matches!(
            handle(&api, &page_index_subject(&deployment), &payload).await,
            Outcome::Retry(_)
        ));
    }

    #[test]
    fn only_infrastructure_failures_are_transient() {
        for code in [Code::Unavailable, Code::Internal, Code::DeadlineExceeded] {
            assert!(transient(&Status::new(code, "")));
        }
        for code in [Code::DataLoss, Code::FailedPrecondition, Code::InvalidArgument] {
            assert!(!transient(&Status::new(code, "")));
        }
    }
}
