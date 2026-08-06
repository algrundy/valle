use tonic::{Request, Response, Status};

use crate::{
    AppState,
    proto::{
        GetDocumentRequest, ViewEnvelope, ViewKind, document_service_server::DocumentService,
        view_envelope::Data,
    },
};

#[derive(Clone)]
pub struct DocumentApi(pub AppState);

#[tonic::async_trait]
impl DocumentService for DocumentApi {
    async fn get_document(
        &self,
        request: Request<GetDocumentRequest>,
    ) -> Result<Response<ViewEnvelope>, Status> {
        let requested_id = request.into_inner().document_id;
        let view = self
            .0
            .views
            .get(&(ViewKind::Document as i32))
            .cloned()
            .ok_or_else(|| Status::not_found("document unavailable"))?;
        let matches = matches!(view.data.as_ref(), Some(Data::Document(document)) if requested_id.is_empty() || document.document_id == requested_id);
        if !matches {
            return Err(Status::not_found("document not found"));
        }
        Ok(Response::new(view))
    }
}
