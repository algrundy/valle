//! Only read-only VAPI catalog and fact RPCs are reachable here.
use crate::{
    Config,
    proto::{
        Catalog, GetCatalogRequest, QueryFactsRequest, QueryFactsResponse,
        composer_service_client::ComposerServiceClient, fact_service_client::FactServiceClient,
    },
};
use std::time::Duration;

use tonic::{
    Request, Status,
    transport::{Channel, Endpoint},
};

const MAX_CATALOG_BYTES: usize = 1024 * 1024;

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
}
