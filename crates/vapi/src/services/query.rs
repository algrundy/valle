use std::time::SystemTime;

use tonic::{Request, Response, Status};

use crate::{
    AppState,
    proto::{
        ExecuteQueryRequest, ExecuteQueryResponse, QueryContract, QueryDiagnostic, QueryReceipt,
        QueryValidation, ViewKind, query_service_server::QueryService,
    },
    query_contract,
};

#[derive(Clone)]
pub struct QueryApi(pub AppState);

#[tonic::async_trait]
impl QueryService for QueryApi {
    async fn validate_query(
        &self,
        request: Request<QueryContract>,
    ) -> Result<Response<QueryValidation>, Status> {
        let contract = request.into_inner();
        let response = match query_contract::compile_contract(&contract) {
            Ok(query) => QueryValidation {
                valid: true,
                normalized_contract: Some(contract),
                diagnostics: vec![],
                valang_digest: query.digest,
            },
            Err(error) => QueryValidation {
                valid: false,
                normalized_contract: Some(contract),
                diagnostics: vec![QueryDiagnostic {
                    code: "invalid_query_contract".into(),
                    message: error.message,
                    field: error.field.into(),
                }],
                valang_digest: String::new(),
            },
        };
        Ok(Response::new(response))
    }

    async fn execute_query(
        &self,
        request: Request<ExecuteQueryRequest>,
    ) -> Result<Response<ExecuteQueryResponse>, Status> {
        let request = request.into_inner();
        let contract = request
            .query
            .ok_or_else(|| Status::invalid_argument("query contract is required"))?;
        let query = query_contract::compile_contract(&contract)
            .map_err(|error| Status::invalid_argument(error.to_string()))?;
        let kind = if request.preferred_view == ViewKind::Unspecified as i32 {
            ViewKind::TramGraph as i32
        } else {
            request.preferred_view
        };
        let view = self
            .0
            .views
            .get(&kind)
            .cloned()
            .ok_or_else(|| Status::invalid_argument("unsupported view kind"))?;
        Ok(Response::new(ExecuteQueryResponse {
            receipt: Some(QueryReceipt {
                query_id: contract.query_id,
                world_id: contract.world_id,
                valang_digest: query.digest,
                accepted_at: Some(SystemTime::now().into()),
            }),
            view: Some(view),
        }))
    }
}
