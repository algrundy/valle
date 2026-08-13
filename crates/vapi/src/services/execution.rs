use std::{pin::Pin, time::SystemTime};

use tokio_stream::{Stream, iter};
use tonic::{Request, Response, Status};

use crate::proto::{
    ExecutionEvent, WatchExecutionRequest, execution_service_server::ExecutionService,
};

#[derive(Clone, Default)]
pub struct ExecutionApi;

type EventStream = Pin<Box<dyn Stream<Item = Result<ExecutionEvent, Status>> + Send>>;

#[tonic::async_trait]
impl ExecutionService for ExecutionApi {
    type WatchExecutionStream = EventStream;

    async fn watch_execution(
        &self,
        request: Request<WatchExecutionRequest>,
    ) -> Result<Response<Self::WatchExecutionStream>, Status> {
        let execution_id = request.into_inner().execution_id;
        if execution_id.is_empty() {
            return Err(Status::invalid_argument("execution_id is required"));
        }
        let events = ["accepted", "acquiring", "extracting", "complete"]
            .into_iter()
            .enumerate()
            .map(move |(index, stage)| {
                Ok(ExecutionEvent {
                    execution_id: execution_id.clone(),
                    sequence: index as u64 + 1,
                    invocation: stage.into(),
                    message: format!("development execution reached {stage}"),
                    occurred_at: Some(SystemTime::now().into()),
                })
            });
        Ok(Response::new(Box::pin(iter(events))))
    }
}
