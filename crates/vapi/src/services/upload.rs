use std::time::{Duration, SystemTime};

use prost_types::Timestamp;
use tonic::{Request, Response, Status};
use uuid::Uuid;

use crate::{
    AppState,
    proto::{
        BeginUploadRequest, BeginUploadResponse, CompleteUploadRequest, CompleteUploadResponse,
        upload_service_server::UploadService,
    },
    state::PendingUpload,
};

const PART_SIZE: u64 = 8 * 1024 * 1024;
const MAX_UPLOAD_SIZE: u64 = 2 * 1024 * 1024 * 1024;

#[derive(Clone)]
pub struct UploadApi(pub AppState);

#[tonic::async_trait]
impl UploadService for UploadApi {
    async fn begin_upload(
        &self,
        request: Request<BeginUploadRequest>,
    ) -> Result<Response<BeginUploadResponse>, Status> {
        let request = request.into_inner();
        if request.filename.trim().is_empty() {
            return Err(Status::invalid_argument("filename is required"));
        }
        if request.byte_length == 0 || request.byte_length > MAX_UPLOAD_SIZE {
            return Err(Status::invalid_argument(
                "upload size is outside the allowed range",
            ));
        }
        let upload_id = Uuid::new_v4().to_string();
        self.0.uploads.write().await.insert(
            upload_id.clone(),
            PendingUpload {
                filename: request.filename,
                byte_length: request.byte_length,
            },
        );
        Ok(Response::new(BeginUploadResponse {
            upload_id,
            part_size: PART_SIZE,
            expires_at: Some(Timestamp::from(
                SystemTime::now() + Duration::from_secs(900),
            )),
        }))
    }

    async fn complete_upload(
        &self,
        request: Request<CompleteUploadRequest>,
    ) -> Result<Response<CompleteUploadResponse>, Status> {
        let request = request.into_inner();
        if request.parts.is_empty() {
            return Err(Status::failed_precondition(
                "at least one completed part is required",
            ));
        }
        let pending = self
            .0
            .uploads
            .write()
            .await
            .remove(&request.upload_id)
            .ok_or_else(|| Status::not_found("upload session not found or expired"))?;
        tracing::info!(filename = %pending.filename, byte_length = pending.byte_length, "accepted development upload session");
        Ok(Response::new(CompleteUploadResponse {
            document_id: format!("document:{}", Uuid::new_v4()),
            status: "quarantine_pending".into(),
        }))
    }
}
