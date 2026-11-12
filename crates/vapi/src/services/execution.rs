//! Bounded loopback dispatch into an already deployed pipeline.
//! Valled resolves the active runner plan; the client supplies only an input.
use std::{pin::Pin, sync::Arc};

use sqlx::PgPool;
use tokio_stream::Stream;
use tonic::{Request, Response, Status};
use uuid::Uuid;
use valle_core::{
    components::ContractId,
    context::ExecutionContext,
    jobs::TypedObjectRef,
    objects::{ContentDigest, ObjectRef},
};
use valled::{
    data::pgsql::postgres::PostgresRepository,
    proto::domain::ScheduleRequest,
    service::{ControlPlane, workflow::NatsWorkflowReadiness},
};

use crate::proto::{
    ArchiveEvidence, ExecutionEvent, ExecutionResult, ExtractedDocument, ExtractedPage, GetExecutionResultRequest,
    ScheduleDocumentRequest, ScheduleDocumentResponse, ScheduleTargetRequest, StageResult,
    TypedObjectReference, WatchExecutionRequest, execution_service_server::ExecutionService,
};
use valled::proto::deploy::DeploymentPlan;
use crate::services::missions::{MinioBuckets, typed_reference};

/// Largest `document-text-v1` artifact read back for display. Matches the
/// Vextract output limit the Investigation pipeline deploys with.
const MAX_DOCUMENT_TEXT_BYTES: u64 = 16 * 1024 * 1024;
const MAX_TARGET_CAPTURE_BYTES: u64 = 8 * 1024 * 1024;
const DOCUMENT_TEXT: &str = "document-text-v1";
const TARGET_JOB: &str = "target-job-v1";
const MAX_TARGET_PATH: usize = 1024;

#[derive(Clone, Default)]
pub struct ExecutionApi {
    pool: Option<PgPool>,
    objects: Option<Arc<MinioBuckets>>,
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
}

type EventStream = Pin<Box<dyn Stream<Item = Result<ExecutionEvent, Status>> + Send>>;

#[tonic::async_trait]
impl ExecutionService for ExecutionApi {
    type WatchExecutionStream = EventStream;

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
            .ok_or_else(|| Status::invalid_argument("PDF input is required"))?;
        let object = input
            .object
            .ok_or_else(|| Status::invalid_argument("Object reference is required"))?;
        let expected_store =
            std::env::var("VAPI_UPLOAD_STORE_ID").unwrap_or_else(|_| "primary".into());
        let expected_bucket =
            std::env::var("VAPI_UPLOAD_BUCKET").unwrap_or_else(|_| "valle-evidence".into());
        if input.contract != "document.pdf"
            || object.store_id != expected_store
            || object.bucket != expected_bucket
            || object.digest_algorithm != "blake3"
            || !hex(&object.digest_hex)
            || object.object_key != format!("sources/blake3/{}.pdf", object.digest_hex)
            || object.media_type != "application/pdf"
            || object.size_bytes == 0
            || object.size_bytes > 16 * 1024 * 1024
        {
            return Err(Status::invalid_argument(
                "Input must be a verified Valle PDF reference",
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
        .map_err(|_| Status::invalid_argument("Invalid PDF reference"))?;
        let repository = Arc::new(PostgresRepository::new(pool.clone()));
        let pdf = ContractId::declared("document.pdf")
            .map_err(|_| Status::internal("Invalid contract"))?;
        let (system_id, deployment_id) = if selected_pipeline {
            let deployment_id = Uuid::parse_str(&request.deployment_id)
                .map_err(|_| Status::invalid_argument("A deployment ID is required"))?;
            let system_id = pdf_pipeline_entry(
                &repository,
                &request.space_id,
                &request.world_id,
                deployment_id,
                &pdf,
            )
            .await?;
            (system_id, Some(deployment_id))
        } else {
            (request.system_id, None)
        };
        let control = ControlPlane::new(repository)
            .with_readiness(Arc::new(NatsWorkflowReadiness::new(jetstream().await?)));
        let nonce = Uuid::new_v4();
        let pipeline_key = deployment_id.map_or_else(
            || request.world_id.clone(),
            |id| id.to_string(),
        );
        let work = ScheduleRequest {
            execution: ExecutionContext::public(
                format!("vux-exec-{nonce}"),
                format!("vux-trace-{nonce}"),
            ),
            world_id: request.world_id.clone(),
            system_id: system_id.clone(),
            inputs: vec![TypedObjectRef { contract: pdf, object: immutable }],
            idempotency_key: format!("{}-{}-v1", pipeline_key, request.source_sha256),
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

    async fn get_execution_result(
        &self,
        request: Request<GetExecutionResultRequest>,
    ) -> Result<Response<ExecutionResult>, Status> {
        let pool = self.pool.as_ref().ok_or_else(|| {
            Status::failed_precondition("Local pipeline scheduling is not enabled")
        })?;
        let request = request.into_inner();
        let deployment_id = Uuid::parse_str(&request.deployment_id)
            .map_err(|_| Status::invalid_argument("A deployment ID is required"))?;
        if request.job_id.is_empty()
            || request.job_id.len() > 200
            || !request.job_id.bytes().all(|b| b.is_ascii_graphic())
        {
            return Err(Status::invalid_argument("A job ID is required"));
        }
        let repository = PostgresRepository::new(pool.clone());
        // Same visibility and entry resolution as admission: a receipt from
        // another workspace or a retired deployment reads nothing.
        let entry = pipeline_entry(&repository, &request.space_id, &request.world_id, deployment_id, None)
            .await?;
        let archive_required = target_binding(&entry).is_ok_and(|binding| binding.require_archive);
        let jetstream = jetstream().await?;
        let mut result = ExecutionResult {
            job_id: request.job_id.clone(),
            system_id: entry.system_id.clone(),
            ..Default::default()
        };
        let mut envelopes = Vec::new();
        let entry_outcome =
            find_outcome(&jetstream, deployment_id, &entry.runner_id, Wanted::Job(&request.job_id)).await?;
        result.stages.push(stage(&entry.runner_id, &entry_outcome));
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
        if archive_required && !envelopes.is_empty() {
            let capture = envelopes[0].outputs.iter()
                .find(|output| output.contract.as_str() == "target-capture-v1")
                .ok_or_else(|| Status::data_loss("The archived acquisition did not report a capture"))?;
            if capture.object.size_bytes() > MAX_TARGET_CAPTURE_BYTES {
                return Err(Status::resource_exhausted("The target capture is too large to inspect"));
            }
            let objects = self.objects.as_ref().ok_or_else(|| {
                Status::failed_precondition("Object storage is not configured")
            })?;
            result.archive = Some(archive_evidence(&objects.read_verified(&capture.object).await?)?);
        }
        if let Some(output) = envelopes
            .iter()
            .flat_map(|envelope| &envelope.outputs)
            .find(|output| output.contract.as_str() == DOCUMENT_TEXT)
        {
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
            result.document = Some(document);
        }
        Ok(Response::new(result))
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
        )
        .await?;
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
        let work = ScheduleRequest {
            execution: ExecutionContext::public(
                format!("vux-exec-{nonce}"),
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
            Some(JobOutcome::Failed(reason)) => ("failed", reason.clone(), String::new(), Vec::new()),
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
    allowed_paths: Vec<String>,
    #[serde(default = "default_methods")]
    methods: Vec<String>,
    store_id: String,
    bucket: String,
    input_prefix: String,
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
    Failed(String),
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
        #[derive(serde::Deserialize)]
        struct DeadLetter {
            reason: String,
            payload: Vec<u8>,
        }
        let letter = serde_json::from_slice::<DeadLetter>(payload).ok()?;
        let job = serde_json::from_slice::<serde_json::Value>(&letter.payload).ok()?;
        let matched = match wanted {
            Wanted::Job(id) => job.get("id")?.as_str()? == id,
            Wanted::Execution(id) => job.pointer("/execution/execution_id")?.as_str()? == id,
        };
        matched.then(|| JobOutcome::Failed(letter.reason))
    })
    .await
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
fn extracted_document(bytes: &[u8]) -> Result<ExtractedDocument, Status> {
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

struct PipelineEntry {
    /// The entry binding, which names the system and its configuration.
    system_id: String,
    /// The runner hosting it, which names its subjects.
    runner_id: String,
    plan: DeploymentPlan,
}

/// Resolve a PDF entry from the same plan that Valled made active for the
/// saved pipeline. Multiple entry systems require an explicit choice.
async fn pdf_pipeline_entry(
    repository: &PostgresRepository,
    space_id: &str,
    world_id: &str,
    deployment_id: Uuid,
    pdf: &ContractId,
) -> Result<String, Status> {
    Ok(pipeline_entry(repository, space_id, world_id, deployment_id, Some(pdf)).await?.system_id)
}

/// Resolves the one root service binding of an active saved pipeline in this
/// workspace: accepting `contract` when given, otherwise any root.
async fn pipeline_entry(
    repository: &PostgresRepository,
    space_id: &str,
    world_id: &str,
    deployment_id: Uuid,
    contract: Option<&ContractId>,
) -> Result<PipelineEntry, Status> {
    if space_id.is_empty() || space_id.len() > 120 {
        return Err(Status::invalid_argument("A workspace ID is required"));
    }
    let unavailable = || Status::unavailable("Could not read the deployed pipeline");
    let visible = repository.running_deployments(space_id).await.map_err(|_| unavailable())?;
    let available = visible.iter().any(|item| {
        item.deployment.deployment_id == deployment_id
            && item.deployment.system_id == world_id
            && item.activation_state == "active"
            && item.composition.is_some()
    });
    if !available {
        return Err(Status::failed_precondition(
            "Deploy this pipeline in the current workspace before running it",
        ));
    }
    let plan = repository
        .resolve_active_deployment_plan(world_id)
        .await
        .map_err(|_| unavailable())?
        .filter(|plan| plan.deployment_id == deployment_id)
        .ok_or_else(|| Status::failed_precondition("The selected deployment is no longer active"))?;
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
