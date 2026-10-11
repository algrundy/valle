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
    ExecutionEvent, ScheduleDocumentRequest, ScheduleDocumentResponse, WatchExecutionRequest,
    execution_service_server::ExecutionService,
};

#[derive(Clone, Default)]
pub struct ExecutionApi {
    pool: Option<PgPool>,
}

impl ExecutionApi {
    pub fn with_pool(mut self, pool: PgPool) -> Self {
        self.pool = Some(pool);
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
        if !valid_name(&request.world_id) || !valid_name(&request.system_id) {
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
        let nats_url = std::env::var("NATS_URL").unwrap_or_else(|_| "nats://127.0.0.1:4222".into());
        let client = async_nats::connect(&nats_url).await.map_err(|error| {
            tracing::warn!(%error, "pipeline readiness connection failed");
            Status::unavailable("Pipeline readiness is unavailable")
        })?;
        let control = ControlPlane::new(Arc::new(PostgresRepository::new(pool.clone())))
            .with_readiness(Arc::new(NatsWorkflowReadiness::new(
                async_nats::jetstream::new(client),
            )));
        let nonce = Uuid::new_v4();
        let dispatch = control
            .schedule(ScheduleRequest {
                execution: ExecutionContext::public(
                    format!("vux-exec-{nonce}"),
                    format!("vux-trace-{nonce}"),
                ),
                world_id: request.world_id.clone(),
                system_id: request.system_id.clone(),
                inputs: vec![TypedObjectRef {
                    contract: ContractId::declared("document.pdf")
                        .map_err(|_| Status::internal("Invalid contract"))?,
                    object: immutable,
                }],
                idempotency_key: format!("{}-{}-v1", request.world_id, request.source_sha256),
                transform_id: None,
            })
            .await
            .map_err(|error| {
                tracing::warn!(%error, "pipeline scheduling failed");
                Status::failed_precondition(format!("Pipeline rejected the document: {error}"))
            })?;
        Ok(Response::new(ScheduleDocumentResponse {
            world_id: request.world_id,
            system_id: request.system_id,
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
}
