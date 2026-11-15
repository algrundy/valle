//! Only read-only VAPI catalog, fact and page-read RPCs are reachable here.
use crate::{
    Config,
    proto::{
        Catalog, GetCatalogRequest, QueryFactsRequest, QueryFactsResponse, QueryFecImportRequest, QueryFecImportResponse, ReadPageRequest,
        ReadPageResponse, SearchPagesRequest, SearchPagesResponse,
        ListPageSearchesRequest, ListPageSearchesResponse, RunSavedSearchRequest, RunSavedSearchResponse,
        composer_service_client::ComposerServiceClient,
        execution_service_client::ExecutionServiceClient, fact_service_client::FactServiceClient,
    },
};
use std::time::Duration;

use tonic::{
    Request, Status,
    transport::{Channel, Endpoint},
};

const MAX_CATALOG_BYTES: usize = 1024 * 1024;
const MAX_PAGE_BYTES: usize = 256 * 1024;

#[derive(Clone)]
pub(crate) struct CatalogClient {
    config: Config,
    channel: Channel,
}

impl CatalogClient {
    pub(crate) fn new(config: Config) -> anyhow::Result<Self> {
        let channel = Endpoint::from_shared(config.endpoint.clone())?
            .connect_timeout(config.timeout)
            .connect_lazy();
        Ok(Self { config, channel })
    }

    pub(crate) fn space_id(&self) -> &str {
        &self.config.space_id
    }

    pub(crate) fn workspace_name(&self) -> &str {
        self.config.workspace_name.as_deref().unwrap_or("the active workspace")
    }

    pub(crate) async fn facts(
        &self,
        mut query: QueryFactsRequest,
    ) -> Result<QueryFactsResponse, Status> {
        query.space_id = self.config.space_id.clone();
        let mut request = Request::new(query);
        request.set_timeout(self.config.timeout + Duration::from_secs(1));
        if let Some(token) = &self.config.token {
            request
                .metadata_mut()
                .insert("authorization", token.clone());
        }
        let mut client =
            FactServiceClient::new(self.channel.clone()).max_decoding_message_size(64 * 1024);
        tokio::time::timeout(self.config.timeout, client.query_facts(request))
            .await
            .map_err(|_| Status::deadline_exceeded("VAPI fact query deadline"))?
            .map(tonic::Response::into_inner)
    }

    pub(crate) async fn catalog(&self) -> Result<Catalog, Status> {
        let mut request = Request::new(GetCatalogRequest {
            space_id: self.config.space_id.clone(),
        });
        // Give the upstream transport a small grace period; the total local
        // deadline below is authoritative and yields a stable deadline error.
        request.set_timeout(self.config.timeout + Duration::from_secs(1));
        if let Some(token) = &self.config.token {
            request
                .metadata_mut()
                .insert("authorization", token.clone());
        }
        let mut client = ComposerServiceClient::new(self.channel.clone())
            .max_decoding_message_size(MAX_CATALOG_BYTES);
        // Enforce a total deadline including connection setup; never replay a
        // failed call behind the model's back.
        tokio::time::timeout(self.config.timeout, client.get_catalog(request))
            .await
            .map_err(|_| Status::deadline_exceeded("VAPI catalog deadline"))?
            .map(tonic::Response::into_inner)
    }

    /// The same `ExecutionService.SearchPages` Vux calls, in the operator's space.
    pub(crate) async fn search_pages(
        &self,
        mut search: SearchPagesRequest,
    ) -> Result<SearchPagesResponse, Status> {
        search.space_id = self.config.space_id.clone();
        let request = self.request(search);
        let mut client =
            ExecutionServiceClient::new(self.channel.clone()).max_decoding_message_size(MAX_PAGE_BYTES);
        tokio::time::timeout(self.config.timeout, client.search_pages(request))
            .await
            .map_err(|_| Status::deadline_exceeded("VAPI page search deadline"))?
            .map(tonic::Response::into_inner)
    }

    /// The same `ExecutionService.ReadPage` Vux calls, in the operator's space.
    pub(crate) async fn read_page(&self, mut read: ReadPageRequest) -> Result<ReadPageResponse, Status> {
        read.space_id = self.config.space_id.clone();
        let request = self.request(read);
        let mut client =
            ExecutionServiceClient::new(self.channel.clone()).max_decoding_message_size(MAX_PAGE_BYTES);
        tokio::time::timeout(self.config.timeout, client.read_page(request))
            .await
            .map_err(|_| Status::deadline_exceeded("VAPI page read deadline"))?
            .map(tonic::Response::into_inner)
    }

    pub(crate) async fn saved_searches(&self) -> Result<ListPageSearchesResponse, Status> {
        let request = self.request(ListPageSearchesRequest { space_id: self.config.space_id.clone() });
        let mut client = ExecutionServiceClient::new(self.channel.clone())
            .max_decoding_message_size(2 * 1024 * 1024);
        tokio::time::timeout(self.config.timeout, client.list_page_searches(request))
            .await.map_err(|_| Status::deadline_exceeded("VAPI saved search deadline"))?
            .map(tonic::Response::into_inner)
    }

    pub(crate) async fn run_saved_search(&self, id: String) -> Result<RunSavedSearchResponse, Status> {
        let request = self.request(RunSavedSearchRequest {
            space_id: self.config.space_id.clone(), source: String::new(), search_id: id,
        });
        let mut client = ExecutionServiceClient::new(self.channel.clone())
            .max_decoding_message_size(MAX_PAGE_BYTES);
        tokio::time::timeout(self.config.timeout, client.run_saved_search(request))
            .await.map_err(|_| Status::deadline_exceeded("VAPI saved search deadline"))?
            .map(tonic::Response::into_inner)
    }

    pub(crate) async fn fec_import(&self, mut query: QueryFecImportRequest) -> Result<QueryFecImportResponse, Status> {
        query.space_id = self.config.space_id.clone();
        let request = self.request(query);
        let mut client = ExecutionServiceClient::new(self.channel.clone()).max_decoding_message_size(64 * 1024);
        tokio::time::timeout(self.config.timeout, client.query_fec_import(request))
            .await.map_err(|_| Status::deadline_exceeded("VAPI FEC query deadline"))?
            .map(tonic::Response::into_inner)
    }

    fn request<T>(&self, message: T) -> Request<T> {
        let mut request = Request::new(message);
        request.set_timeout(self.config.timeout + Duration::from_secs(1));
        if let Some(token) = &self.config.token {
            request.metadata_mut().insert("authorization", token.clone());
        }
        request
    }
}
