use tonic::{Request, Response, Status};

use crate::{
    AppState,
    proto::{ExecuteQueryRequest, ViewEnvelope, ViewKind, query_service_server::QueryService},
};

#[derive(Clone)]
pub struct QueryApi(pub AppState);

#[tonic::async_trait]
impl QueryService for QueryApi {
    async fn execute_query(
        &self,
        request: Request<ExecuteQueryRequest>,
    ) -> Result<Response<ViewEnvelope>, Status> {
        let request = request.into_inner();
        let kind = if request.preferred_view == ViewKind::Unspecified as i32 {
            ViewKind::EntityGraph as i32
        } else {
            request.preferred_view
        };
        self.0
            .views
            .get(&kind)
            .cloned()
            .map(Response::new)
            .ok_or_else(|| Status::invalid_argument("unsupported view kind"))
    }
}
