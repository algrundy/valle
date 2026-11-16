//! Bounded loopback dispatch into an already deployed pipeline.
//! Valled resolves the active runner plan; the client supplies only an input.
use std::{pin::Pin, sync::Arc};

use prost::Message;
use sqlx::PgPool;
use tokio_stream::Stream;
use tonic::{Request, Response, Status};
use uuid::Uuid;
use valle_core::{
    components::ContractId,
    context::ExecutionContext,
    jobs::TypedObjectRef,
    objects::{ContentDigest, ObjectRef},
    plans::ScopePolicy,
};
use valled::{
    data::pgsql::postgres::PostgresRepository,
    proto::domain::ScheduleRequest,
    service::{ControlPlane, workflow::NatsWorkflowReadiness},
};

use crate::proto::{
    ArchiveEvidence, ExecutionEvent, ExecutionResult, ExtractedDocument, ExtractedPage, GetExecutionResultRequest,
    IndexExecutionResultRequest, IndexExecutionResultResponse, PageBalance, ReadPageRequest, ReadPageResponse,
    ListPageSearchesRequest, ListPageSearchesResponse, SavePageSearchRequest, SavedPageSearch,
    RunSavedSearchRequest, RunSavedSearchResponse, SearchPagesRequest, SearchPagesResponse, ScheduleDocumentRequest, ScheduleDocumentResponse, ScheduleTargetRequest, StageResult,
    TypedObjectReference, WatchExecutionRequest, execution_service_server::ExecutionService,
};
use valled::proto::deploy::DeploymentPlan;
use vsearch::{Page, PageIndex, PageSource};

pub mod page_index;
mod dataset;
mod fec;

use crate::services::missions::{MinioBuckets, typed_reference};
use crate::services::upload::upload_format;

/// Largest `document-text-v1` artifact read back for display. Matches the
/// Vextract output limit the Investigation pipeline deploys with.
const MAX_DOCUMENT_TEXT_BYTES: u64 = 16 * 1024 * 1024;
const MAX_TARGET_CAPTURE_BYTES: u64 = 8 * 1024 * 1024;
const DOCUMENT_TEXT: &str = "document-text-v1";
const TARGET_JOB: &str = "target-job-v1";
const MAX_TARGET_PATH: usize = 1024;
const MAX_SEARCH_QUERY: usize = 256;
const DEFAULT_SEARCH_HITS: usize = 10;
const MAX_SEARCH_HITS: usize = 50;
const MAX_SAVED_SEARCH_SOURCE: usize = 16 * 1024;
const PAGE_SEARCH_INDEX: &str = "extracted-pages";

fn check_label(value: &str, message: &'static str) -> Result<(), Status> {
    if value.is_empty() || value.len() > 200 || !value.bytes().all(|b| b.is_ascii_graphic()) {
        return Err(Status::invalid_argument(message));
    }
    Ok(())
}

/// The reference stored with an indexed artifact; its digest is checked again
/// when the bytes are read.
fn object_ref(object: &crate::proto::ImmutableObjectReference) -> Result<ObjectRef, Status> {
    let corrupt = || Status::data_loss("The indexed artifact reference is invalid");
    let digest = match object.digest_algorithm.as_str() {
        "blake3" => ContentDigest::blake3(&object.digest_hex),
        "sha256" => ContentDigest::sha256(&object.digest_hex),
        _ => return Err(corrupt()),
    }
    .map_err(|_| corrupt())?;
    ObjectRef::immutable(
        &object.store_id,
        &object.bucket,
        &object.object_key,
        digest,
        object.size_bytes,
        &object.media_type,
    )
    .map_err(|_| corrupt())
}

fn search_error(error: vsearch::Error) -> Status {
    tracing::warn!(%error, "page index failed");
    Status::internal("The page index failed")
}

impl From<vsearch::PageHit> for crate::proto::PageHit {
    fn from(hit: vsearch::PageHit) -> Self {
        Self {
            workspace_id: hit.workspace_id,
            filing_id: hit.filing_id,
            artifact_id: hit.artifact_id,
            artifact_digest: hit.artifact_digest,
            page: hit.page,
            evidence_ref: hit.evidence_ref,
            start: hit.start,
            end: hit.end,
            snippet: hit.snippet,
            world_id: hit.world_id,
            execution_id: hit.execution_id,
            contribution_balance: hit
                .metadata
                .as_deref()
                .and_then(|bytes| PageBalance::decode(bytes).ok()),
        }
    }
}

fn index_pages(
    index: &mut PageIndex,
    workspace_id: &str,
    world_id: &str,
    execution_id: &str,
    filing_id: &str,
    document: &ExtractedDocument,
    balance: Option<&PageBalance>,
) -> vsearch::Result<usize> {
    let reference = document.artifact.as_ref().map(Message::encode_to_vec);
    let digest = document
        .artifact
        .as_ref()
        .and_then(|reference| reference.object.as_ref())
        .filter(|object| !object.digest_hex.is_empty())
        .map(|object| format!("{}:{}", object.digest_algorithm, object.digest_hex));
    let metadata = balance.map(Message::encode_to_vec);
    let pages = document.pages.iter().map(|page| Page {
        number: page.page,
        start: page.start,
        end: page.end,
        evidence_ref: &page.evidence_ref,
        text: &page.text,
        metadata: balance
            .filter(|balance| balance.evidence_ref == page.evidence_ref)
            .and(metadata.as_deref()),
    });
    index.index(
        &PageSource {
            workspace_id,
            world_id,
            execution_id,
            filing_id,
            artifact_id: &document.artifact_id,
            artifact_digest: digest.as_deref(),
            artifact_ref: reference.as_deref(),
        },
        pages,
    )
}

#[derive(Clone, Default)]
pub struct ExecutionApi {
    fec: Option<fec::Reader>,
    pool: Option<PgPool>,
    objects: Option<Arc<MinioBuckets>>,
    page_index_path: Option<std::path::PathBuf>,
    saved_search_writes: Arc<std::sync::Mutex<()>>,
    pages: Arc<std::sync::Mutex<Option<PageIndex>>>,
}

impl ExecutionApi {
    pub fn with_pool(mut self, pool: PgPool) -> Self {
        self.pool = Some(pool);
        self
    }

    /// Where verified worker outputs are read back from.
    pub fn with_objects(mut self, objects: Arc<MinioBuckets>) -> Self {
        self.objects = Some(objects);
        self
    }

    pub fn with_page_index_path(mut self, path: std::path::PathBuf) -> Self {
        self.page_index_path = Some(path);
        self
    }

    /// Whether this API can verify and index queued completions.
    pub fn indexes_completions(&self) -> bool {
        self.pool.is_some() && self.objects.is_some()
    }

    fn saved_search_dir(&self, space_id: &str) -> Result<std::path::PathBuf, Status> {
        check_label(space_id, "A workspace ID is required")?;
        let path = self.page_index_path.as_ref().ok_or_else(|| Status::unavailable("Saved search storage is not configured"))?;
        Ok(path.join("saved-searches").join(blake3::hash(space_id.as_bytes()).to_hex().as_str()))
    }

    fn page_hits(
        &self,
        space_id: &str,
        filing_id: &str,
        query: &str,
        world_id: Option<&str>,
        limit: usize,
    ) -> Result<Vec<crate::proto::PageHit>, Status> {
        let hits = self.with_pages(|index| index.search(space_id, filing_id, query, world_id, limit))?;
        Ok(hits.into_iter().map(Into::into).collect())
    }

    fn with_pages<T>(&self, run: impl FnOnce(&mut PageIndex) -> vsearch::Result<T>) -> Result<T, Status> {
        let mut pages = self.pages.lock().map_err(|_| Status::internal("The page index is unavailable"))?;
        if pages.is_none() {
            *pages = Some(PageIndex::open(self.page_index_path.as_deref()).map_err(search_error)?);
        }
        run(pages.as_mut().expect("initialized above")).map_err(search_error)
    }

    /// Resolves one admission receipt to its worker result, reading back the
    /// verified `document-text-v1` artifact when one was produced. Reading a
    /// result never writes the page index.
    async fn execution_result(&self, request: GetExecutionResultRequest) -> Result<ExecutionResult, Status> {
        Ok(self.execution_result_verified(request, false).await?.0)
    }

    /// The result plus the verified bytes and deployed plan behind it, for the
    /// explicit indexing RPC.
    async fn execution_result_verified(
        &self,
        request: GetExecutionResultRequest,
        require_active: bool,
    ) -> Result<(ExecutionResult, Option<VerifiedText>), Status> {
        let pool = self.pool.as_ref().ok_or_else(|| {
            Status::failed_precondition("Local pipeline scheduling is not enabled")
        })?;
        let deployment_id = Uuid::parse_str(&request.deployment_id)
            .map_err(|_| Status::invalid_argument("A deployment ID is required"))?;
        if request.job_id.is_empty()
            || request.job_id.len() > 200
            || !request.job_id.bytes().all(|b| b.is_ascii_graphic())
        {
            return Err(Status::invalid_argument("A job ID is required"));
        }
        let repository = PostgresRepository::new(pool.clone());
        let entry = pipeline_entry(
            &repository, &request.space_id, &request.world_id, deployment_id, None, require_active,
        ).await?;
        let archive_required = target_binding(&entry).is_ok_and(|binding| binding.require_archive);
        let jetstream = jetstream().await?;
        let mut result = ExecutionResult {
            job_id: request.job_id.clone(),
            system_id: entry.system_id.clone(),
            input_contract: entry.plan.runners.iter()
                .flat_map(|runner| &runner.plan.bindings)
                .find(|binding| binding.id == entry.system_id)
                .and_then(|binding| (binding.accepts.len() == 1).then(|| binding.accepts.first()).flatten())
                .map(|contract| contract.as_str().to_owned()).unwrap_or_default(),
            ..Default::default()
        };
        let mut envelopes = Vec::new();
        let entry_outcome =
            find_outcome(&jetstream, deployment_id, &entry.runner_id, Wanted::Job(&request.job_id)).await?;
        result.stages.push(stage(&entry.runner_id, &entry_outcome));
        if let Some(JobOutcome::Failed(failure)) = &entry_outcome {
            result.execution_id.clone_from(&failure.execution_id);
        }
        if let Some(JobOutcome::Completed(envelope)) = entry_outcome {
            result.execution_id = envelope.execution_id.clone();
            envelopes.push(envelope);
            // Routed hops carry the same execution id under new job ids.
            for runner in downstream_runners(&entry.plan, &entry.runner_id) {
                let outcome = find_outcome(
                    &jetstream,
                    deployment_id,
                    &runner,
                    Wanted::Execution(&result.execution_id),
                )
                .await?;
                result.stages.push(stage(&runner, &outcome));
                if let Some(JobOutcome::Completed(envelope)) = outcome {
                    envelopes.push(envelope);
                }
            }
        }
        let failed = result.stages.iter().find(|stage| stage.state == "failed");
        let pending = result.stages.iter().find(|stage| stage.state == "pending");
        (result.state, result.message) = match (failed, pending) {
            (Some(stage), _) => ("failed".into(), format!("{}: {}", stage.system_id, stage.message)),
            (None, Some(stage)) if stage.system_id == entry.runner_id && archive_required => (
                "pending".into(),
                "Waiting for the target fetch and WARC archive commit".into(),
            ),
            (None, Some(stage)) if stage.system_id == entry.runner_id => (
                "pending".into(),
                "The worker has not reported a result for this job yet".into(),
            ),
            (None, Some(stage)) => (
                "pending".into(),
                format!("Waiting for {} to report its routed job", stage.system_id),
            ),
            (None, None) => ("completed".into(), String::new()),
        };
        for envelope in &envelopes {
            result.outputs.extend(
                envelope
                    .outputs
                    .iter()
                    .map(|output| typed_reference(output.contract.as_str(), &output.object)),
            );
        }
        let capture = envelopes.first().and_then(|envelope| envelope.outputs.iter()
            .find(|output| output.contract.as_str() == "target-capture-v1"));
        let mut captured = None;
        if let Some(capture) = capture.filter(|_| archive_required || result.state == "completed") {
            if capture.object.size_bytes() > MAX_TARGET_CAPTURE_BYTES {
                return Err(Status::resource_exhausted("The target capture is too large to inspect"));
            }
            let objects = self.objects.as_ref().ok_or_else(|| {
                Status::failed_precondition("Object storage is not configured")
            })?;
            let bytes = objects.read_verified(&capture.object).await?;
            if archive_required {
                result.archive = Some(archive_evidence(&bytes)?);
            }
            captured = Some(bytes);
        } else if archive_required && !envelopes.is_empty() {
            return Err(Status::data_loss("The archived acquisition did not report a capture"));
        }
        let mut verified = None;
        let mut text = None;
        for envelope in &envelopes {
            if let Some(output) = envelope.outputs.iter().find(|output| output.contract.as_str() == DOCUMENT_TEXT) {
                text = Some((envelope, output));
                break;
            }
        }
        if let Some((producer, output)) = text {
            if output.object.size_bytes() > MAX_DOCUMENT_TEXT_BYTES {
                return Err(Status::resource_exhausted(
                    "The extracted artifact is too large to display",
                ));
            }
            let objects = self.objects.as_ref().ok_or_else(|| {
                Status::failed_precondition("Object storage is not configured")
            })?;
            let bytes = objects.read_verified(&output.object).await?;
            let mut document = extracted_document(&bytes)?;
            if result.archive.as_ref().is_some_and(|archive| archive.payload_sha256 != document.source_sha256) {
                return Err(Status::data_loss("Extracted document does not match the archived payload"));
            }
            document.artifact = Some(typed_reference(DOCUMENT_TEXT, &output.object));
            if result.state == "completed" {
                if let Some(bytes) = captured.as_deref() {
                    result.filing_id = capture_filing_id(bytes, &document.source_sha256)?.unwrap_or_default();
                }
            }
            result.document = Some(document);
            verified = Some(VerifiedText {
                tram_id: producer.tram_id.clone(),
                binding_id: producer.binding_id.clone(),
                document: bytes,
                capture: captured,
                plan: entry.plan.clone(),
            });
        }
        Ok((result, verified))
    }

    /// Derives the Texas filing ID from the exact capture, refusing one whose
    /// body digest is not the extraction's source digest, then indexes the
    /// verified extraction. Returns after the index commit.
    fn index_verified(
        &self,
        workspace_id: &str,
        world_id: &str,
        execution_id: &str,
        document: &ExtractedDocument,
        document_bytes: &[u8],
        capture: &[u8],
    ) -> Result<(String, usize), Status> {
        let filing_id = capture_filing_id(capture, &document.source_sha256)?
            .ok_or_else(|| Status::failed_precondition("The capture does not identify a Texas filing"))?;
        let balance = filing_balance(document_bytes, capture);
        let pages = self.with_pages(|index| {
            index_pages(index, workspace_id, world_id, execution_id, &filing_id, document, balance.as_ref())
        })?;
        Ok((filing_id, pages))
    }
}

/// What a result read verified, kept for the explicit indexing RPC.
struct VerifiedText {
    tram_id: String,
    binding_id: String,
    document: Vec<u8>,
    capture: Option<Vec<u8>>,
    plan: DeploymentPlan,
}

/// Whether the deployed plan opted this producer's page text into indexing.
/// Plans pinned before the option existed have no pins, so nothing is.
fn opted_in(plan: &DeploymentPlan, tram_id: &str, binding_id: &str) -> bool {
    plan.runners.iter().any(|runner| {
        runner.plan.tram_id == tram_id
            && runner
                .plan
                .page_index
                .iter()
                .any(|pin| pin.binding_id == binding_id && pin.contract.as_str() == DOCUMENT_TEXT)
    })
}

type EventStream = Pin<Box<dyn Stream<Item = Result<ExecutionEvent, Status>> + Send>>;

#[tonic::async_trait]
impl ExecutionService for ExecutionApi {
    type WatchExecutionStream = EventStream;

    async fn query_fec_import(
        &self, request: Request<crate::proto::QueryFecImportRequest>,
    ) -> Result<Response<crate::proto::QueryFecImportResponse>, Status> {
        self.read_fec_import(request.into_inner()).await.map(Response::new)
    }

    async fn list_datasets(
        &self, request: Request<crate::proto::ListDatasetsRequest>,
    ) -> Result<Response<crate::proto::ListDatasetsResponse>, Status> {
        self.list_datasets(&request.into_inner().space_id).await.map(Response::new)
    }

    async fn query_dataset(
        &self, request: Request<crate::proto::QueryDatasetRequest>,
    ) -> Result<Response<crate::proto::QueryDatasetResponse>, Status> {
        self.query_dataset(request.into_inner()).await.map(Response::new)
    }

    async fn schedule_document(
        &self,
        request: Request<ScheduleDocumentRequest>,
    ) -> Result<Response<ScheduleDocumentResponse>, Status> {
        let pool = self.pool.as_ref().ok_or_else(|| {
            Status::failed_precondition("Local pipeline scheduling is not enabled")
        })?;
        let request = request.into_inner();
        let valid_name = |value: &str| {
            !value.is_empty()
                && value.len() <= 120
                && value
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
        };
        let selected_pipeline = !request.space_id.is_empty() || !request.deployment_id.is_empty();
        if !valid_name(&request.world_id) || (!selected_pipeline && !valid_name(&request.system_id)) {
            return Err(Status::invalid_argument(
                "A deployed world and root system are required",
            ));
        }
        let hex = |value: &str| value.len() == 64 && value.bytes().all(|b| b.is_ascii_hexdigit());
        if !hex(&request.source_sha256) {
            return Err(Status::invalid_argument("A source SHA-256 is required"));
        }
        let input = request
            .input
            .ok_or_else(|| Status::invalid_argument("A source input is required"))?;
        let object = input
            .object
            .ok_or_else(|| Status::invalid_argument("Object reference is required"))?;
        let expected_store =
            std::env::var("VAPI_UPLOAD_STORE_ID").unwrap_or_else(|_| "primary".into());
        let expected_bucket =
            std::env::var("VAPI_UPLOAD_BUCKET").unwrap_or_else(|_| "valle-evidence".into());
        let (contract, extension, maximum_bytes, _) = upload_format(&object.media_type)
            .ok_or_else(|| Status::invalid_argument("Unsupported pipeline upload format"))?;
        if input.contract != contract
            || (!selected_pipeline && contract != "document.pdf")
            || object.store_id != expected_store
            || object.bucket != expected_bucket
            || object.digest_algorithm != "blake3"
            || !hex(&object.digest_hex)
            || object.object_key != format!("sources/blake3/{}.{extension}", object.digest_hex)
            || object.size_bytes == 0
            || object.size_bytes > maximum_bytes as u64
        {
            return Err(Status::invalid_argument(
                "Input must be a verified Valle upload for the selected pipeline",
            ));
        }
        let immutable = ObjectRef::immutable(
            &object.store_id,
            &object.bucket,
            &object.object_key,
            ContentDigest::blake3(&object.digest_hex)
                .map_err(|_| Status::invalid_argument("Invalid digest"))?,
            object.size_bytes,
            &object.media_type,
        )
        .map_err(|_| Status::invalid_argument("Invalid source reference"))?;
        let repository = Arc::new(PostgresRepository::new(pool.clone()));
        let contract = ContractId::declared(contract)
            .map_err(|_| Status::internal("Invalid contract"))?;
        let (system_id, deployment_id) = if selected_pipeline {
            let deployment_id = Uuid::parse_str(&request.deployment_id)
                .map_err(|_| Status::invalid_argument("A deployment ID is required"))?;
            let entry = pipeline_entry(
                &repository,
                &request.space_id,
                &request.world_id,
                deployment_id,
                Some(&contract),
                true,
            )
            .await?;
            if entry.plan.runners.iter().any(|runner| {
                runner.plan.tram_id == entry.runner_id && runner.plan.security.scope == ScopePolicy::TenantOnly
            }) {
                return Err(Status::failed_precondition(
                    "This upload requires a pipeline that accepts public input",
                ));
            }
            (entry.system_id, Some(deployment_id))
        } else {
            (request.system_id, None)
        };
        let control = ControlPlane::new(repository)
            .with_readiness(Arc::new(NatsWorkflowReadiness::new(jetstream().await?)));
        let nonce = Uuid::new_v4();
        let execution_id = format!("vux-exec-{nonce}");
        let pipeline_key = deployment_id.map_or_else(
            || request.world_id.clone(),
            |id| id.to_string(),
        );
        let input_key = if contract.as_str() == "document.pdf" {
            &request.source_sha256
        } else {
            immutable.digest().hex()
        };
        let idempotency_key = format!("{pipeline_key}-{input_key}-v1");
        let work = ScheduleRequest {
            execution: ExecutionContext::public(
                execution_id.clone(),
                format!("vux-trace-{nonce}"),
            ),
            world_id: request.world_id.clone(),
            system_id: system_id.clone(),
            inputs: vec![TypedObjectRef { contract, object: immutable }],
            idempotency_key,
            transform_id: None,
        };
        let dispatch = match deployment_id {
            Some(id) => control.schedule_native_in_deployment(work, id).await,
            None => control.schedule(work).await,
        }
        .map_err(|error| {
            tracing::warn!(%error, "pipeline scheduling failed");
            Status::failed_precondition(format!("Pipeline rejected the document: {error}"))
        })?;
        Ok(Response::new(ScheduleDocumentResponse {
            world_id: request.world_id,
            system_id,
            replayed: Some(dispatch.envelope.job.execution.execution_id != execution_id),
            execution_id: dispatch.envelope.job.execution.execution_id,
            trace_id: dispatch.envelope.job.execution.trace_id,
            job_id: dispatch.envelope.job.id,
            dispatch_id: dispatch.dispatch_id.to_string(),
        }))
    }

    async fn watch_execution(
        &self,
        _request: Request<WatchExecutionRequest>,
    ) -> Result<Response<Self::WatchExecutionStream>, Status> {
        Err(Status::unimplemented(
            "Execution status is not connected to live pipeline events yet",
        ))
    }

    async fn list_pipeline_runs(
        &self,
        request: Request<crate::proto::ListPipelineRunsRequest>,
    ) -> Result<Response<crate::proto::ListPipelineRunsResponse>, Status> {
        use crate::proto::{ListPipelineRunsResponse, PipelineRunReceipt};
        use chrono::{DateTime, Utc};

        let request = request.into_inner();
        check_label(&request.space_id, "A workspace ID is required")?;
        let deployment_id = if request.deployment_id.is_empty() {
            None
        } else {
            Some(Uuid::parse_str(&request.deployment_id)
                .map_err(|_| Status::invalid_argument("A valid deployment ID is required"))?)
        };
        let pool = self.pool.as_ref()
            .ok_or_else(|| Status::unavailable("Pipeline admission history is unavailable"))?;
        type RunRow = (String, Uuid, String, String, DateTime<Utc>, String);
        let mut rows = sqlx::query_as::<_, RunRow>(
            r#"SELECT d.system_id, d.id, run.job_id, run.execution_id, run.created_at, run.contract
               FROM system_deployments d
               CROSS JOIN LATERAL (
                   SELECT j.payload->>'id' AS job_id,
                          j.payload #>> '{execution,execution_id}' AS execution_id,
                          j.created_at, j.payload #>> '{inputs,0,contract}' AS contract
                   FROM dispatch_outbox o JOIN jobs j ON j.id = o.job_id
                   WHERE o.subject COLLATE "C" >= 'valle.deployments.' || replace(d.id::text, '-', '') || '.runners.'
                     AND o.subject COLLATE "C" < 'valle.deployments.' || replace(d.id::text, '-', '') || '.runners/'
                     AND j.payload #>> '{inputs,0,contract}' IN ('document.pdf', 'target-job-v1', 'fec-committee-transactions.zip')
                     AND (j.payload #> '{workflow,trail}' IS NULL OR j.payload #> '{workflow,trail}' = '[]'::jsonb)
                     AND j.payload->>'id' IS NOT NULL AND j.payload #>> '{execution,execution_id}' IS NOT NULL
                   ORDER BY j.created_at DESC, j.id DESC LIMIT 101
               ) run
               WHERE d.tenant_id = $1 AND ($2::uuid IS NULL OR d.id = $2)
                 AND EXISTS (SELECT 1 FROM composition_submissions cs JOIN virlang_submissions s
                     ON s.id = cs.submission_id WHERE s.manifest_digest = d.manifest_digest
                     AND cs.space_id = $1 AND cs.world_id = d.system_id)
               ORDER BY run.created_at DESC, run.job_id DESC LIMIT 101"#,
        )
        .bind(&request.space_id)
        .bind(deployment_id)
        .fetch_all(pool).await.map_err(|error| {
            tracing::warn!(%error, "could not list workspace pipeline runs");
            Status::unavailable("Could not read pipeline admission history")
        })?;
        let truncated = rows.len() > 100;
        rows.truncate(100);
        let runs = rows.into_iter().map(|(world_id, deployment_id, job_id, execution_id, time, input_contract)| {
            PipelineRunReceipt {
                world_id, deployment_id: deployment_id.to_string(), job_id, execution_id,
                admitted_at: Some(prost_types::Timestamp { seconds: time.timestamp(), nanos: time.timestamp_subsec_nanos() as i32 }),
                input_contract,
            }
        }).collect();
        Ok(Response::new(ListPipelineRunsResponse { runs, truncated }))
    }

    async fn get_execution_result(
        &self,
        request: Request<GetExecutionResultRequest>,
    ) -> Result<Response<ExecutionResult>, Status> {
        Ok(Response::new(self.execution_result(request.into_inner()).await?))
    }

    async fn index_execution_result(
        &self,
        request: Request<IndexExecutionResultRequest>,
    ) -> Result<Response<IndexExecutionResultResponse>, Status> {
        let request = request.into_inner();
        let filing_id = request.filing_id;
        let receipt = request.result.ok_or_else(|| Status::invalid_argument("An execution result is required"))?;
        let (result, verified) = self.execution_result_verified(receipt.clone(), true).await?;
        if result.state != "completed" {
            return Err(Status::failed_precondition("Only a completed execution can be indexed"));
        }
        let (Some(document), Some(verified)) = (result.document, verified) else {
            return Err(Status::failed_precondition("No extracted document"));
        };
        // The same authority as the consumer: only the deployed opt-in.
        if !opted_in(&verified.plan, &verified.tram_id, &verified.binding_id) {
            return Err(Status::failed_precondition(
                "This deployment did not opt its extracted text into page indexing",
            ));
        }
        if result.filing_id.is_empty() {
            return Err(Status::failed_precondition("The execution has no verified filing ID"));
        }
        if !filing_id.is_empty() && filing_id != result.filing_id {
            return Err(Status::invalid_argument("Expected filing ID does not match the verified capture"));
        }
        let capture = verified
            .capture
            .as_deref()
            .ok_or_else(|| Status::failed_precondition("The execution has no target capture"))?;
        let (_, pages) = self.index_verified(
            &receipt.space_id,
            &receipt.world_id,
            &result.execution_id,
            &document,
            &verified.document,
            capture,
        )?;
        Ok(Response::new(IndexExecutionResultResponse {
            artifact_id: document.artifact_id,
            artifact: document.artifact,
            pages_indexed: pages as u32,
        }))
    }

    async fn search_pages(
        &self,
        request: Request<SearchPagesRequest>,
    ) -> Result<Response<SearchPagesResponse>, Status> {
        let request = request.into_inner();
        check_label(&request.space_id, "A workspace ID is required")?;
        if !request.filing_id.is_empty() { check_label(&request.filing_id, "Invalid filing ID")?; }
        if request.query.trim().is_empty() || request.query.len() > MAX_SEARCH_QUERY {
            return Err(Status::invalid_argument("A search query of at most 256 bytes is required"));
        }
        let limit = match request.limit {
            0 => DEFAULT_SEARCH_HITS,
            limit => (limit as usize).min(MAX_SEARCH_HITS),
        };
        let hits = self.page_hits(&request.space_id, &request.filing_id, &request.query, None, limit)?;
        Ok(Response::new(SearchPagesResponse { hits }))
    }

    async fn run_saved_search(
        &self,
        request: Request<RunSavedSearchRequest>,
    ) -> Result<Response<RunSavedSearchResponse>, Status> {
        let request = request.into_inner();
        check_label(&request.space_id, "A workspace ID is required")?;
        let source = if request.source.is_empty() {
            check_label(&request.search_id, "A saved search ID is required")?;
            let file = self.saved_search_dir(&request.space_id)?.join(saved_search_key(&request.search_id));
            read_saved_search(&file)?.1
        } else { request.source };
        let (search, filing_id) = compile_saved_search(&source, &request.search_id)?;
        let limit = (search.limit as usize).clamp(1, MAX_SEARCH_HITS);
        let hits = self.page_hits(&request.space_id, &filing_id, &search.text, Some(&search.world), limit)?;
        Ok(Response::new(RunSavedSearchResponse { search_id: search.id, search_digest: search.digest, hits }))
    }

    async fn save_page_search(&self, request: Request<SavePageSearchRequest>) -> Result<Response<SavedPageSearch>, Status> {
        let request = request.into_inner();
        let (search, _) = compile_saved_search(&request.source, &request.search_id)?;
        let dir = self.saved_search_dir(&request.space_id)?;
        std::fs::create_dir_all(&dir).map_err(|_| Status::internal("Could not create saved search storage"))?;
        let path = dir.join(saved_search_key(&search.id));
        // Vapi owns this local store. Serializing writes makes the cap apply
        // to concurrent saves while reads see the previous or new file.
        let _guard = self.saved_search_writes.lock()
            .map_err(|_| Status::internal("Saved search storage is unavailable"))?;
        if !path.exists() {
            let count = std::fs::read_dir(&dir).map_err(|_| Status::internal("Could not list saved searches"))?
                .filter(|entry| entry.as_ref().is_ok_and(|entry| entry.path().extension().is_some_and(|ext| ext == "json")))
                .take(100).count();
            if count == 100 {
                return Err(Status::resource_exhausted("This workspace already has 100 saved searches"));
            }
        }
        let temp = dir.join(format!(".{}.tmp", Uuid::new_v4()));
        let stored = serde_json::to_vec(&(&search.id, &request.source))
            .map_err(|_| Status::internal("Could not encode the saved search"))?;
        let written = (|| -> std::io::Result<()> {
            use std::{io::Write, os::unix::fs::OpenOptionsExt};
            let mut file = std::fs::OpenOptions::new().create_new(true).write(true).mode(0o600).open(&temp)?;
            file.write_all(&stored)?;
            file.sync_all()?;
            std::fs::rename(&temp, &path)
        })();
        if written.is_err() {
            let _ = std::fs::remove_file(temp);
            return Err(Status::internal("Could not save the search"));
        }
        Ok(Response::new(SavedPageSearch { search_id: search.id, source: request.source }))
    }

    async fn list_page_searches(&self, request: Request<ListPageSearchesRequest>) -> Result<Response<ListPageSearchesResponse>, Status> {
        let dir = self.saved_search_dir(&request.into_inner().space_id)?;
        let files = match std::fs::read_dir(dir) {
            Ok(files) => files,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(Response::new(ListPageSearchesResponse::default()));
            }
            Err(_) => return Err(Status::internal("Could not list saved searches")),
        };
        let mut searches = Vec::new();
        for file in files {
            let path = file.map_err(|_| Status::internal("Could not list saved searches"))?.path();
            if path.extension().and_then(|value| value.to_str()) != Some("json") { continue; }
            if searches.len() == 100 {
                return Err(Status::resource_exhausted("Saved search list exceeds 100 entries"));
            }
            let (search_id, source) = read_saved_search(&path)?;
            searches.push(SavedPageSearch { search_id, source });
        }
        searches.sort_by(|a, b| a.search_id.cmp(&b.search_id));
        Ok(Response::new(ListPageSearchesResponse { searches }))
    }

    async fn read_page(&self, request: Request<ReadPageRequest>) -> Result<Response<ReadPageResponse>, Status> {
        let request = request.into_inner();
        check_label(&request.space_id, "A workspace ID is required")?;
        check_label(&request.filing_id, "A filing ID is required")?;
        // Only an artifact indexed in this workspace resolves; anything else
        // reads as absent, whether or not it exists elsewhere.
        let artifact = self
            .with_pages(|index| index.artifact_ref(&request.space_id, &request.filing_id, &request.artifact_id))?
            .ok_or_else(|| Status::not_found("No such indexed page in this workspace"))?;
        let artifact = TypedObjectReference::decode(artifact.as_slice())
            .map_err(|_| Status::data_loss("The indexed artifact reference is invalid"))?;
        let object = artifact.object.as_ref().ok_or_else(|| Status::data_loss("The indexed artifact has no object"))?;
        let object = object_ref(object)?;
        if object.size_bytes() > MAX_DOCUMENT_TEXT_BYTES {
            return Err(Status::resource_exhausted("The extracted artifact is too large to display"));
        }
        let objects = self
            .objects
            .as_ref()
            .ok_or_else(|| Status::failed_precondition("Object storage is not configured"))?;
        let document = extracted_document(&objects.read_verified(&object).await?)?;
        if document.artifact_id != request.artifact_id {
            return Err(Status::data_loss("The indexed artifact does not match its object"));
        }
        let page = document
            .pages
            .into_iter()
            .find(|page| page.page == request.page)
            .ok_or_else(|| Status::not_found("No such indexed page in this workspace"))?;
        Ok(Response::new(ReadPageResponse {
            workspace_id: request.space_id,
            filing_id: request.filing_id,
            artifact: Some(artifact),
            artifact_id: document.artifact_id,
            document_id: document.document_id,
            page_count: document.page_count,
            page: Some(page),
        }))
    }

    async fn schedule_target(
        &self,
        request: Request<ScheduleTargetRequest>,
    ) -> Result<Response<ScheduleDocumentResponse>, Status> {
        let pool = self.pool.as_ref().ok_or_else(|| {
            Status::failed_precondition("Local pipeline scheduling is not enabled")
        })?;
        let objects = self
            .objects
            .as_ref()
            .ok_or_else(|| Status::failed_precondition("Object storage is not configured"))?;
        let request = request.into_inner();
        let deployment_id = Uuid::parse_str(&request.deployment_id)
            .map_err(|_| Status::invalid_argument("A deployment ID is required"))?;
        if request.path.is_empty() || request.path.len() > MAX_TARGET_PATH {
            return Err(Status::invalid_argument("A target path is required"));
        }
        let repository = Arc::new(PostgresRepository::new(pool.clone()));
        let contract = ContractId::declared(TARGET_JOB)
            .map_err(|_| Status::internal("Invalid contract"))?;
        let entry = pipeline_entry(
            &repository,
            &request.space_id,
            &request.world_id,
            deployment_id,
            Some(&contract),
            true,
        )
        .await?;
        if entry.plan.runners.iter().any(|runner| {
            runner.plan.tram_id == entry.runner_id && runner.plan.security.scope == ScopePolicy::TenantOnly
        }) {
            return Err(Status::failed_precondition(
                "This target fetch requires a pipeline that accepts public input",
            ));
        }
        let binding = target_binding(&entry)?;
        // The job is bounded by what this deployment pinned, not by the client.
        if !path_allowed(&request.path, &binding.allowed_paths) {
            return Err(Status::permission_denied(
                "This path is not allowed by the deployed target binding",
            ));
        }
        if !binding.methods.iter().any(|method| method == "GET") {
            return Err(Status::failed_precondition("The deployed target binding does not allow GET"));
        }
        let job = serde_json::json!({"schema_version": 1, "method": "GET", "path": request.path});
        let scope = serde_json::json!({
            "store_id": binding.store_id, "bucket": binding.bucket, "prefix": binding.input_prefix,
        });
        let input = objects.write_request(&scope, &job, &contract).await?;
        let control = ControlPlane::new(repository)
            .with_readiness(Arc::new(NatsWorkflowReadiness::new(jetstream().await?)));
        let nonce = Uuid::new_v4();
        let execution_id = format!("vux-exec-{nonce}");
        let work = ScheduleRequest {
            execution: ExecutionContext::public(
                execution_id.clone(),
                format!("vux-trace-{nonce}"),
            ),
            world_id: request.world_id.clone(),
            system_id: entry.system_id.clone(),
            // Same job on the same deployment replays the first admission.
            idempotency_key: format!("{deployment_id}-{}-v1", input.object.digest().hex()),
            inputs: vec![input],
            transform_id: None,
        };
        let dispatch = control
            .schedule_native_in_deployment(work, deployment_id)
            .await
            .map_err(|error| {
                tracing::warn!(%error, "target scheduling failed");
                Status::failed_precondition(format!("Pipeline rejected the target job: {error}"))
            })?;
        Ok(Response::new(ScheduleDocumentResponse {
            world_id: request.world_id,
            system_id: entry.system_id,
            replayed: Some(dispatch.envelope.job.execution.execution_id != execution_id),
            execution_id: dispatch.envelope.job.execution.execution_id,
            trace_id: dispatch.envelope.job.execution.trace_id,
            job_id: dispatch.envelope.job.id,
            dispatch_id: dispatch.dispatch_id.to_string(),
        }))
    }
}

async fn jetstream() -> Result<async_nats::jetstream::Context, Status> {
    let nats_url = std::env::var("NATS_URL").unwrap_or_else(|_| "nats://127.0.0.1:4222".into());
    let client = async_nats::connect(&nats_url).await.map_err(|error| {
        tracing::warn!(%error, "pipeline connection failed");
        Status::unavailable("The pipeline message bus is unavailable")
    })?;
    Ok(async_nats::jetstream::new(client))
}

fn stage(system_id: &str, outcome: &Option<JobOutcome>) -> StageResult {
    let (state, message, job_id, outputs): (&str, String, String, Vec<TypedObjectReference>) =
        match outcome {
            None => ("pending", String::new(), String::new(), Vec::new()),
            Some(JobOutcome::Failed(failure)) => (
                "failed", failure.reason.clone(), failure.job_id.clone(), Vec::new(),
            ),
            Some(JobOutcome::Completed(envelope)) => (
                "completed",
                String::new(),
                envelope.job_id.clone(),
                envelope
                    .outputs
                    .iter()
                    .map(|output| typed_reference(output.contract.as_str(), &output.object))
                    .collect(),
            ),
        };
    StageResult { system_id: system_id.into(), state: state.into(), message, job_id, outputs }
}

/// Every runner reachable from `entry` through the deployed routes, in
/// breadth-first order, excluding the entry itself.
fn downstream_runners(plan: &DeploymentPlan, entry: &str) -> Vec<String> {
    let mut seen = vec![entry.to_owned()];
    let mut next = 0;
    while next < seen.len() {
        let current = seen[next].clone();
        next += 1;
        for runner in plan.runners.iter().filter(|runner| runner.plan.tram_id == current) {
            for route in &runner.plan.routes {
                if !seen.contains(&route.target_tram_id) {
                    seen.push(route.target_tram_id.clone());
                }
            }
        }
    }
    seen.split_off(1)
}

/// The same rule Vhttp applies: an exact path, or a prefix ending in `/`.
fn path_allowed(path: &str, allowed: &[String]) -> bool {
    path.starts_with('/')
        && !path.contains(['?', '#', '%', '\\'])
        && !path.split('/').any(|part| part == "." || part == "..")
        && allowed
            .iter()
            .any(|prefix| path == prefix || (prefix.ends_with('/') && path.starts_with(prefix.as_str())))
}

#[derive(serde::Deserialize)]
struct TargetBinding {
    #[serde(default)]
    require_archive: bool,
    #[serde(default)]
    target_connection_id: String,
    allowed_paths: Vec<String>,
    #[serde(default = "default_methods")]
    methods: Vec<String>,
    store_id: String,
    bucket: String,
    input_prefix: String,
}

fn saved_search_key(id: &str) -> String {
    format!("{}.json", blake3::hash(id.as_bytes()).to_hex())
}

fn read_saved_search(path: &std::path::Path) -> Result<(String, String), Status> {
    let bytes = std::fs::read(path).map_err(|error| match error.kind() {
        std::io::ErrorKind::NotFound => Status::not_found("No such saved search in this workspace"),
        _ => Status::internal("Saved search could not be loaded"),
    })?;
    serde_json::from_slice(&bytes).map_err(|_| Status::data_loss("Saved search could not be decoded"))
}

fn compile_saved_search(source: &str, search_id: &str) -> Result<(valang::SearchManifest, String), Status> {
        if source.is_empty() || source.len() > MAX_SAVED_SEARCH_SOURCE {
            return Err(Status::invalid_argument("Saved search source must be 1 byte to 16 KiB"));
        }
        let manifest = valang::compile(
            source,
            valang::CompileOptions::client(valang::LanguageProfile::Valle),
        )
        .map_err(|error| Status::invalid_argument(format!("Saved search does not compile: {error}")))?;
        let mut searches = manifest
            .searches
            .into_iter()
            .filter(|search| search_id.is_empty() || search.id == search_id);
        let search = match (searches.next(), searches.next()) {
            (Some(search), None) => search,
            (None, _) => return Err(Status::not_found("No such search block in this source")),
            (Some(_), Some(_)) => return Err(Status::invalid_argument("Name the search block to run")),
        };
        if search.index != PAGE_SEARCH_INDEX {
            return Err(Status::invalid_argument("Only `index: extracted-pages` searches can run here"));
        }
        let filing_id = match search.filters.as_slice() {
            [filter] if filter.component.is_empty()
                && filter.field == "filing-id"
                && filter.operator == valang::QueryOperator::Eq =>
            {
                filter.value.clone()
            }
            _ => return Err(Status::invalid_argument("A page search needs exactly one `filing-id|eq|<id>` filter")),
        };
        check_label(&filing_id, "A filing ID is required")?;
        if search.text.trim().is_empty() || search.text.len() > MAX_SEARCH_QUERY {
            return Err(Status::invalid_argument("A search text of at most 256 bytes is required"));
        }
    Ok((search, filing_id))
}

fn filing_balance(document: &[u8], capture: &[u8]) -> Option<PageBalance> {
    let mapping = serde_json::from_str::<valle_core::label_mappings::LabelMapping>(include_str!(
        "tec-contribution-balance.json"
    )).ok()?;
    mapping.validate().ok()?;
    let document = serde_json::from_slice(document).ok()?;
    let provenance = serde_json::from_slice(capture).ok()?;
    let fact = mapping.evaluate(&document, Some(&provenance), 1).facts.into_iter().next()?;
    Some(PageBalance {
        cents: fact.object.strip_prefix("USD:")?.parse().ok()?,
        period_end: fact.evidence.pointer("/fields/period_end/value")?.as_str()?.to_owned(),
        evidence_ref: fact.evidence.get("evidence_ref")?.as_str()?.to_owned(),
    })
}

fn capture_filing_id(bytes: &[u8], source_sha256: &str) -> Result<Option<String>, Status> {
    #[derive(serde::Deserialize)]
    struct Capture {
        body_sha256: String,
        final_url: String,
    }
    let capture: Capture = serde_json::from_slice(bytes)
        .map_err(|_| Status::data_loss("Invalid target capture provenance"))?;
    if capture.body_sha256 != source_sha256 {
        return Err(Status::data_loss("Extracted document does not match its target capture"));
    }
    let url = reqwest::Url::parse(&capture.final_url)
        .map_err(|_| Status::data_loss("Invalid target capture URL"))?;
    if url.scheme() != "https" || url.host_str() != Some("prd.tecprd.ethicsefile.com") {
        return Ok(None);
    }
    let filing = url.path_segments().and_then(|mut parts| parts.next_back())
        .and_then(|name| name.strip_prefix("ScrubbedReport_"))
        .and_then(|name| name.strip_suffix(".PDF"))
        .filter(|id| !id.is_empty() && id.len() <= 20 && id.bytes().all(|byte| byte.is_ascii_digit()));
    Ok(filing.map(str::to_owned))
}

fn archive_evidence(bytes: &[u8]) -> Result<ArchiveEvidence, Status> {
    #[derive(serde::Deserialize)]
    struct Capture {
        body_sha256: String,
        archive: Receipt,
    }
    #[derive(serde::Deserialize)]
    struct Receipt {
        schema_version: u32,
        capture_id: String,
        warc_record_id: String,
        index_key: String,
        parquet: ParquetRow,
        payload_sha256: String,
    }
    #[derive(serde::Deserialize)]
    struct ParquetRow {
        key: String,
        row: u64,
    }

    let capture: Capture = serde_json::from_slice(bytes)
        .map_err(|_| Status::data_loss("The target capture has no valid archive receipt"))?;
    let receipt = capture.archive;
    let valid_digest = |value: &str| value.len() == 64
        && value.bytes().all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase());
    if receipt.schema_version != 1
        || !valid_digest(&receipt.capture_id)
        || !valid_digest(&receipt.payload_sha256)
        || receipt.payload_sha256 != capture.body_sha256
        || receipt.warc_record_id.is_empty() || receipt.index_key.is_empty() || receipt.parquet.key.is_empty()
    {
        return Err(Status::data_loss("The archive receipt does not match the target capture"));
    }
    Ok(ArchiveEvidence {
        capture_id: receipt.capture_id,
        warc_record_id: receipt.warc_record_id,
        index_key: receipt.index_key,
        parquet_key: receipt.parquet.key,
        parquet_row: receipt.parquet.row,
        payload_sha256: receipt.payload_sha256,
    })
}

fn default_methods() -> Vec<String> {
    vec!["GET".into()]
}

/// The entry's target binding exactly as the active deployment generated it.
/// What an active deployment's single target-job-v1 entry may fetch, from the
/// binding pinned in its plan. None when it has no such entry.
pub(in crate::services) async fn deployed_target(
    repository: &PostgresRepository,
    space_id: &str,
    world_id: &str,
    deployment_id: Uuid,
) -> Result<Option<crate::proto::PipelineTarget>, Status> {
    let contract = ContractId::declared(TARGET_JOB).map_err(|_| Status::internal("Invalid contract"))?;
    let entry = match pipeline_entry(repository, space_id, world_id, deployment_id, Some(&contract), true).await {
        Ok(entry) => entry,
        Err(status) if status.code() == tonic::Code::FailedPrecondition => return Ok(None),
        Err(status) => return Err(status),
    };
    let Ok(binding) = target_binding(&entry) else { return Ok(None) };
    Ok(Some(crate::proto::PipelineTarget {
        entry_system_id: entry.system_id,
        connection_id: binding.target_connection_id,
        allowed_paths: binding.allowed_paths,
        methods: binding.methods,
    }))
}

fn target_binding(entry: &PipelineEntry) -> Result<TargetBinding, Status> {
    let invalid = || Status::failed_precondition("The deployed entry system has no target binding");
    let configuration = entry
        .plan
        .runners
        .iter()
        .find(|runner| runner.plan.tram_id == entry.runner_id)
        .and_then(|runner| runner.service.as_ref())
        .and_then(|service| service.native.as_ref())
        .map(|native| &native.configuration)
        .ok_or_else(invalid)?;
    let binding = configuration
        .get("bindings")
        .and_then(|bindings| bindings.get(&entry.system_id))
        .ok_or_else(invalid)?;
    serde_json::from_value(binding.clone()).map_err(|_| invalid())
}

enum JobOutcome {
    Completed(valle_core::transport::ResultEnvelope),
    Failed(FailedJob),
}

struct FailedJob {
    reason: String,
    job_id: String,
    execution_id: String,
}

#[derive(Clone, Copy)]
enum Wanted<'a> {
    Job(&'a str),
    Execution(&'a str),
}

/// Finds one runner's report: its result envelope on the runner's output
/// subject, or its dead letter. The entry job is found by job id; a routed
/// hop, whose job id Vroster assigned, by the execution it belongs to.
/// Neither stream is consumed; an ephemeral ordered consumer reads the
/// retained messages once.
async fn find_outcome(
    jetstream: &async_nats::jetstream::Context,
    deployment_id: Uuid,
    runner_id: &str,
    wanted: Wanted<'_>,
) -> Result<Option<JobOutcome>, Status> {
    use valled::deploy::{names, runtime};
    let output = names::runner_output_subject(deployment_id, runner_id);
    let completed = scan_subject(jetstream, runtime::COMMANDS_STREAM, &output, |payload| {
        serde_json::from_slice::<valle_core::transport::ResultEnvelope>(payload)
            .ok()
            .filter(|envelope| match wanted {
                Wanted::Job(id) => envelope.job_id == id,
                Wanted::Execution(id) => envelope.execution_id == id,
            })
            .map(JobOutcome::Completed)
    })
    .await?;
    if completed.is_some() {
        return Ok(completed);
    }
    let dead = names::runner_dead_letter_subject(deployment_id, runner_id);
    scan_subject(jetstream, runtime::DEAD_LETTER_STREAM, &dead, |payload| {
        failed_job(payload, wanted).map(JobOutcome::Failed)
    })
    .await
}

fn failed_job(payload: &[u8], wanted: Wanted<'_>) -> Option<FailedJob> {
    #[derive(serde::Deserialize)]
    struct DeadLetter {
        reason: String,
        payload: Vec<u8>,
    }
    let letter = serde_json::from_slice::<DeadLetter>(payload).ok()?;
    // Some work envelopes are dead-lettered because validation failed.
    // Extract only the identities needed to match an admitted run.
    let envelope = serde_json::from_slice::<serde_json::Value>(&letter.payload).ok()?;
    let job_id = envelope.pointer("/job/id")?.as_str()?;
    let execution_id = envelope.pointer("/job/execution/execution_id")
        .and_then(serde_json::Value::as_str).unwrap_or_default();
    let matched = match wanted {
        Wanted::Job(id) => job_id == id,
        Wanted::Execution(id) => !execution_id.is_empty() && execution_id == id,
    };
    matched.then(|| FailedJob {
        reason: letter.reason,
        job_id: job_id.to_owned(),
        execution_id: execution_id.to_owned(),
    })
}

async fn scan_subject<T>(
    jetstream: &async_nats::jetstream::Context,
    stream: &str,
    subject: &str,
    matches: impl Fn(&[u8]) -> Option<T>,
) -> Result<Option<T>, Status> {
    use async_nats::jetstream::consumer::{DeliverPolicy, pull::OrderedConfig};
    use tokio_stream::StreamExt as _;
    let unavailable = |error: &dyn std::fmt::Display| {
        tracing::warn!(%error, stream, "result lookup failed");
        Status::unavailable("Pipeline results are unavailable")
    };
    let Ok(stream) = jetstream.get_stream(stream).await else {
        return Ok(None);
    };
    let mut consumer = stream
        .create_consumer(OrderedConfig {
            filter_subject: subject.to_owned(),
            deliver_policy: DeliverPolicy::All,
            ..Default::default()
        })
        .await
        .map_err(|error| unavailable(&error))?;
    let pending = consumer.info().await.map_err(|error| unavailable(&error))?.num_pending;
    if pending == 0 {
        return Ok(None);
    }
    let mut messages = consumer.messages().await.map_err(|error| unavailable(&error))?;
    let scan = async {
        while let Some(message) = messages.next().await {
            let message = message.map_err(|error| unavailable(&error))?;
            if let Some(found) = matches(&message.payload) {
                return Ok(Some(found));
            }
            if message.info().map_err(|error| unavailable(&error))?.pending == 0 {
                break;
            }
        }
        Ok(None)
    };
    tokio::time::timeout(std::time::Duration::from_secs(15), scan)
        .await
        .map_err(|_| Status::deadline_exceeded("Reading pipeline results timed out"))?
}

/// Builds the page-addressed view of a verified `document-text-v1` artifact.
/// The page map must partition the canonical text exactly; anything else is
/// a corrupt artifact, not something to display approximately.
pub(crate) fn extracted_document(bytes: &[u8]) -> Result<ExtractedDocument, Status> {
    #[derive(serde::Deserialize)]
    struct Text {
        artifact_id: String,
        document_id: String,
        canonical_text: String,
        pages: Vec<Page>,
        source: Source,
        extraction: Extraction,
    }
    #[derive(serde::Deserialize)]
    struct Page {
        page: u32,
        start: u64,
        end: u64,
        evidence_ref: String,
    }
    #[derive(serde::Deserialize)]
    struct Source {
        sha256: String,
        media_type: String,
    }
    #[derive(serde::Deserialize)]
    struct Extraction {
        reader: String,
        reader_version: String,
        page_count: u32,
        ocr: bool,
    }
    let corrupt = || Status::data_loss("The extracted artifact's page map does not match its text");
    let text: Text = serde_json::from_slice(bytes)
        .map_err(|_| Status::data_loss("The extracted artifact is not document-text-v1"))?;
    // Byte offset of every code point, plus the end.
    let boundaries: Vec<usize> = text
        .canonical_text
        .char_indices()
        .map(|(index, _)| index)
        .chain(std::iter::once(text.canonical_text.len()))
        .collect();
    let mut expected_start = 0u64;
    let mut pages = Vec::with_capacity(text.pages.len());
    for page in text.pages {
        if page.start != expected_start || page.end < page.start {
            return Err(corrupt());
        }
        let start = *boundaries.get(page.start as usize).ok_or_else(corrupt)?;
        let end = *boundaries.get(page.end as usize).ok_or_else(corrupt)?;
        expected_start = page.end;
        pages.push(ExtractedPage {
            page: page.page,
            start: page.start,
            end: page.end,
            evidence_ref: page.evidence_ref,
            text: text.canonical_text[start..end].to_owned(),
        });
    }
    if expected_start as usize != boundaries.len() - 1
        || pages.len() != text.extraction.page_count as usize
    {
        return Err(corrupt());
    }
    Ok(ExtractedDocument {
        artifact: None,
        artifact_id: text.artifact_id,
        document_id: text.document_id,
        source_sha256: text.source.sha256,
        source_media_type: text.source.media_type,
        reader: text.extraction.reader,
        reader_version: text.extraction.reader_version,
        page_count: text.extraction.page_count,
        ocr: text.extraction.ocr,
        pages,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn artifact(text: &str, pages: serde_json::Value, page_count: u32) -> Vec<u8> {
        serde_json::to_vec(&serde_json::json!({
            "schema_version": 1, "artifact_id": "a1", "document_id": "document:sha256:ab",
            "canonical_text": text, "pages": pages,
            "source": {"object": {}, "sha256": "ab", "media_type": "application/pdf"},
            "extraction": {"reader": "poppler-pdftotext-layout-v1", "reader_version": "24",
                           "binding_digest": "x", "normalization": "nfc",
                           "offset_unit": "unicode_code_point", "page_count": page_count,
                           "ocr": false}
        }))
        .unwrap()
    }

    #[test]
    fn a_target_path_must_be_exactly_allowed_or_under_a_slash_prefix() {
        let exact = vec!["/public/cf/2026/pdfs/ScrubbedReport_101040189.PDF".to_owned()];
        assert!(path_allowed("/public/cf/2026/pdfs/ScrubbedReport_101040189.PDF", &exact));
        // Not a prefix match: the other filing and look-alikes are refused.
        assert!(!path_allowed("/public/cf/2026/pdfs/ScrubbedReport_101035303.PDF", &exact));
        assert!(!path_allowed("/public/cf/2026/pdfs/ScrubbedReport_101040189.PDFx", &exact));
        assert!(!path_allowed("/public/cf/2026/pdfs/ScrubbedReport_101040189.PDF?x=1", &exact));
        let folder = vec!["/public/cf/2026/pdfs/".to_owned()];
        assert!(path_allowed("/public/cf/2026/pdfs/ScrubbedReport_101035303.PDF", &folder));
        assert!(!path_allowed("/public/cf/2026/pdfs/../secret", &folder));
        assert!(!path_allowed("/public/cf/2026/pdfs/%2e%2e/secret", &folder));
        assert!(!path_allowed("public/cf/2026/pdfs/a.PDF", &folder));
    }

    #[test]
    fn dead_letter_matches_the_job_inside_the_work_envelope() {
        let work = serde_json::to_vec(&serde_json::json!({
            "schema_version": 1,
            "system_id": "texas",
            "tram_id": "vhttp",
            "job": { "id": "job-1", "execution": { "execution_id": "exec-1" } }
        })).unwrap();
        let letter = serde_json::to_vec(&serde_json::json!({
            "schema_version": 1,
            "reason": "target request failed",
            "source_subject": "valle.deployments.test.runners.vhttp.commands",
            "payload": work
        })).unwrap();
        for wanted in [Wanted::Job("job-1"), Wanted::Execution("exec-1")] {
            let failure = failed_job(&letter, wanted).unwrap();
            assert_eq!(failure.execution_id, "exec-1");
            let stage = stage("vhttp", &Some(JobOutcome::Failed(failure)));
            assert_eq!(stage.state, "failed");
            assert_eq!(stage.job_id, "job-1");
            assert_eq!(stage.message, "target request failed");
        }
        assert!(failed_job(&letter, Wanted::Job("job-2")).is_none());
        assert!(failed_job(&letter, Wanted::Execution("exec-2")).is_none());
    }

    #[test]
    fn the_target_binding_is_read_from_the_deployed_configuration_shape() {
        let binding: TargetBinding = serde_json::from_value(serde_json::json!({
            "input_contract": "target-job-v1", "target_connection_id": "tec-efile",
            "store_id": "primary", "bucket": "valle-evidence", "input_prefix": "targets/jobs",
            "allowed_paths": ["/public/cf/2026/pdfs/ScrubbedReport_101040189.PDF"],
            "document_pdf": {"output_contract": "document.pdf"}
        }))
        .unwrap();
        assert_eq!(binding.methods, ["GET"]);
        assert_eq!(binding.input_prefix, "targets/jobs");
    }

    #[test]
    fn pages_are_sliced_by_code_point() {
        // "é" and "€" are multi-byte: byte offsets would split them.
        let bytes = artifact(
            "Café one\n€5 two",
            serde_json::json!([
                {"page": 1, "start": 0, "end": 9, "evidence_ref": "p1"},
                {"page": 2, "start": 9, "end": 15, "evidence_ref": "p2"}
            ]),
            2,
        );
        let document = extracted_document(&bytes).unwrap();
        assert_eq!(document.page_count, 2);
        assert_eq!(document.pages[0].text, "Café one\n");
        assert_eq!(document.pages[1].text, "€5 two");
        assert_eq!(document.pages[1].evidence_ref, "p2");
        assert_eq!(document.source_sha256, "ab");
    }

    #[test]
    fn a_page_map_that_does_not_partition_the_text_is_refused() {
        let gap = artifact(
            "abcdef",
            serde_json::json!([
                {"page": 1, "start": 0, "end": 2, "evidence_ref": "p1"},
                {"page": 2, "start": 3, "end": 6, "evidence_ref": "p2"}
            ]),
            2,
        );
        assert_eq!(extracted_document(&gap).unwrap_err().code(), tonic::Code::DataLoss);
        let short = artifact(
            "abcdef",
            serde_json::json!([{"page": 1, "start": 0, "end": 4, "evidence_ref": "p1"}]),
            1,
        );
        assert_eq!(extracted_document(&short).unwrap_err().code(), tonic::Code::DataLoss);
        let past_end = artifact(
            "ab",
            serde_json::json!([{"page": 1, "start": 0, "end": 9, "evidence_ref": "p1"}]),
            1,
        );
        assert_eq!(extracted_document(&past_end).unwrap_err().code(), tonic::Code::DataLoss);
    }

}

#[cfg(test)]
mod page_search_test;

struct PipelineEntry {
    /// The entry binding, which names the system and its configuration.
    system_id: String,
    /// The runner hosting it, which names its subjects.
    runner_id: String,
    plan: DeploymentPlan,
}

/// Resolve a PDF entry from the same plan that Valled made active for the
/// saved pipeline. Multiple entry systems require an explicit choice.
async fn pipeline_entry(
    repository: &PostgresRepository,
    space_id: &str,
    world_id: &str,
    deployment_id: Uuid,
    contract: Option<&ContractId>,
    require_active: bool,
) -> Result<PipelineEntry, Status> {
    if space_id.is_empty() || space_id.len() > 120 {
        return Err(Status::invalid_argument("A workspace ID is required"));
    }
    let plan = repository
        .workspace_composition_plan(space_id, world_id, deployment_id, require_active)
        .await
        .map_err(|_| Status::unavailable("Could not read the deployed pipeline"))?
        .ok_or_else(|| Status::failed_precondition("The pipeline is unavailable in this workspace"))?;
    let routed = |id: &str| {
        plan.runners
            .iter()
            .any(|runner| runner.plan.routes.iter().any(|route| route.target_binding_id == id))
    };
    let mut candidates = plan
        .runners
        .iter()
        .filter(|runner| runner.service.is_some())
        .flat_map(|runner| runner.plan.bindings.iter().map(move |binding| (runner, binding)))
        .filter(|(_, binding)| {
            !routed(&binding.id)
                && contract.is_none_or(|contract| {
                    binding.accepts.len() == 1 && binding.accepts.contains(contract)
                })
        });
    let entry = candidates.next().map(|(runner, binding)| (runner.plan.tram_id.clone(), binding.id.clone()));
    match (entry, candidates.next()) {
        (Some((runner_id, system_id)), None) => Ok(PipelineEntry { system_id, runner_id, plan }),
        _ => Err(Status::failed_precondition(match contract {
            Some(contract) => format!("The deployed pipeline must have one {} entry system", contract.as_str()),
            None => "The deployed pipeline must have one entry system".to_owned(),
        })),
    }
}
