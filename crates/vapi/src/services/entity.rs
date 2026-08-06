use tonic::{Request, Response, Status};

use crate::{
    AppState,
    proto::{
        EntitySummary, GetEntityGraphRequest, SearchEntitiesRequest, SearchEntitiesResponse,
        ViewEnvelope, ViewKind, entity_service_server::EntityService, view_envelope::Data,
    },
};

#[derive(Clone)]
pub struct EntityApi(pub AppState);

#[tonic::async_trait]
impl EntityService for EntityApi {
    async fn search_entities(
        &self,
        request: Request<SearchEntitiesRequest>,
    ) -> Result<Response<SearchEntitiesResponse>, Status> {
        let request = request.into_inner();
        let query = request.query.to_lowercase();
        let limit = request.limit.clamp(1, 100) as usize;
        let graph = self
            .0
            .views
            .get(&(ViewKind::EntityGraph as i32))
            .and_then(|view| view.data.as_ref());
        let Data::EntityGraph(graph) =
            graph.ok_or_else(|| Status::internal("entity graph unavailable"))?
        else {
            return Err(Status::internal("invalid entity graph fixture"));
        };
        let entities = graph
            .nodes
            .iter()
            .filter(|node| query.is_empty() || node.label.to_lowercase().contains(&query))
            .take(limit)
            .map(|node| EntitySummary {
                id: node.id.clone(),
                entity_type: node.entity_type.clone(),
                label: node.label.clone(),
                subtitle: node.subtitle.clone(),
            })
            .collect();
        Ok(Response::new(SearchEntitiesResponse { entities }))
    }

    async fn get_entity_graph(
        &self,
        _request: Request<GetEntityGraphRequest>,
    ) -> Result<Response<ViewEnvelope>, Status> {
        self.0
            .views
            .get(&(ViewKind::EntityGraph as i32))
            .cloned()
            .map(Response::new)
            .ok_or_else(|| Status::not_found("entity graph unavailable"))
    }
}
