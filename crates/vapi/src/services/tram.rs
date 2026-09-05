use tonic::{Request, Response, Status};

use crate::{
    AppState,
    proto::{
        GetTramGraphRequest, ViewEnvelope, ViewKind, tram_service_server::TramService,
        view_envelope::Data,
    },
};

#[derive(Clone)]
pub struct TramApi(pub AppState);

#[tonic::async_trait]
impl TramService for TramApi {
    async fn get_tram_graph(
        &self,
        request: Request<GetTramGraphRequest>,
    ) -> Result<Response<ViewEnvelope>, Status> {
        let request = request.into_inner();
        let view = self
            .0
            .views
            .get(&(ViewKind::TramGraph as i32))
            .cloned()
            .ok_or_else(|| Status::not_found("tram graph unavailable"))?;
        let matches_world = matches!(
            view.data.as_ref(),
            Some(Data::TramGraph(graph))
                if request.world_id.is_empty()
                    || graph.nodes.iter().any(|node| node.world_id == request.world_id)
        );
        if !matches_world {
            return Err(Status::not_found("world not found"));
        }
        Ok(Response::new(view))
    }
}
