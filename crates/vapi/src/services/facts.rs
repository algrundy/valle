//! A bounded read-only bridge to the existing resident fact service.
//! The operator fixes all authority; model requests contain only filters.
use std::{net::IpAddr, path::Path, time::Duration};

use anyhow::{Context, ensure};
use reqwest::{
    Client, Url,
    header::{AUTHORIZATION, HeaderMap, HeaderValue},
};
use serde_json::{Value, json};
use tonic::{Request, Response, Status};

use crate::proto::{QueryFactsRequest, QueryFactsResponse, fact_service_server::FactService};

const MAX_PAGE_BYTES: usize = 60 * 1024;
const DEADLINE: Duration = Duration::from_secs(4);

#[derive(Clone, Default)]
pub struct FactApi {
    backend: Option<Backend>,
}

#[derive(Clone)]
struct Backend {
    client: Client,
    url: Url,
    headers: HeaderMap,
    context_space_id: String,
    binding_id: String,
}

impl FactApi {
    pub fn from_env() -> anyhow::Result<Self> {
        match std::env::var("VAPI_FACT_SERVICE_CONFIG") {
            Ok(path) => Self::from_file(Path::new(&path)),
            Err(std::env::VarError::NotPresent) => Ok(Self::default()),
            Err(_) => anyhow::bail!("VAPI_FACT_SERVICE_CONFIG is invalid"),
        }
    }

    pub fn enabled(&self) -> bool {
        self.backend.is_some()
    }

    /// Read an operator-owned local configuration; never a tool argument.
    pub fn from_file(path: &Path) -> anyhow::Result<Self> {
        ensure!(
            std::fs::metadata(path)?.len() <= 16 * 1024,
            "fact configuration is too large"
        );
        let config: Value = serde_json::from_slice(&std::fs::read(path)?)
            .context("invalid fact-service configuration JSON")?;
        let keys = [
            "endpoint",
            "token_file",
            "principal_id",
            "space_id",
            "deployment_id",
            "binding_id",
            "context_space_id",
        ];
        let object = config
            .as_object()
            .context("fact configuration must be an object")?;
        ensure!(
            object.len() == keys.len() && object.keys().all(|key| keys.contains(&key.as_str())),
            "unexpected or missing fact configuration fields"
        );
        let field = |name: &str| -> anyhow::Result<&str> {
            let value = config[name]
                .as_str()
                .context("fact configuration fields must be strings")?;
            ensure!(
                !value.is_empty() && value.len() <= 4096 && !value.chars().any(char::is_control),
                "invalid fact configuration field"
            );
            Ok(value)
        };
        let url = endpoint(field("endpoint")?)?.join("v1/facts/query")?;
        let token_path = Path::new(field("token_file")?);
        ensure!(
            std::fs::metadata(token_path)?.len() <= 4097,
            "fact token is too large"
        );
        let token =
            std::fs::read_to_string(token_path).context("cannot read fact-service token file")?;
        let token = token.strip_suffix('\n').unwrap_or(&token);
        ensure!(
            (16..=4096).contains(&token.len()) && token.bytes().all(|b| (33..=126).contains(&b)),
            "invalid fact-service token"
        );
        let mut authorization = HeaderValue::from_str(&format!("Bearer {token}"))?;
        authorization.set_sensitive(true);
        let mut headers = HeaderMap::new();
        headers.insert(AUTHORIZATION, authorization);
        for (header, name) in [
            ("x-valle-principal-id", "principal_id"),
            ("x-valle-space-id", "space_id"),
            ("x-valle-deployment-id", "deployment_id"),
        ] {
            headers.insert(header, HeaderValue::from_str(field(name)?)?);
        }
        uuid::Uuid::parse_str(field("deployment_id")?).context("invalid fact deployment ID")?;
        Ok(Self {
            backend: Some(Backend {
                client: Client::builder()
                    .timeout(DEADLINE)
                    .redirect(reqwest::redirect::Policy::none())
                    .no_proxy()
                    .build()?,
                url,
                headers,
                context_space_id: field("context_space_id")?.to_owned(),
                binding_id: field("binding_id")?.to_owned(),
            }),
        })
    }
}

fn endpoint(value: &str) -> anyhow::Result<Url> {
    let url = Url::parse(value).context("invalid fact-service endpoint")?;
    let host = url.host_str().unwrap_or("").trim_matches(['[', ']']);
    ensure!(
        url.scheme() == "http"
            && (host == "localhost" || host.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback()))
            && url.username().is_empty()
            && url.password().is_none()
            && url.path() == "/"
            && url.query().is_none()
            && url.fragment().is_none(),
        "fact-service endpoint must be loopback HTTP without credentials, path, query or fragment"
    );
    Ok(url)
}

fn validate(query: &QueryFactsRequest) -> Result<(), Status> {
    if !(1..=50).contains(&query.limit) {
        return Err(Status::invalid_argument("limit must be 1–50"));
    }
    for value in [&query.subject, &query.predicate, &query.object, &query.after]
        .into_iter()
        .flatten()
    {
        if value.is_empty() || value.len() > 4096 || value.chars().any(char::is_control) {
            return Err(Status::invalid_argument("invalid fact filter"));
        }
    }
    Ok(())
}

fn validate_page(bytes: &[u8], query: &QueryFactsRequest) -> Result<(), Status> {
    let page: Value =
        serde_json::from_slice(bytes).map_err(|_| Status::data_loss("invalid fact page"))?;
    let facts = page["facts"]
        .as_array()
        .ok_or_else(|| Status::data_loss("invalid fact page"))?;
    if facts.len() > query.limit as usize
        || !(page
            .get("next_after")
            .is_some_and(|v| v.is_null() || v.is_string()))
    {
        return Err(Status::data_loss("invalid fact page"));
    }
    for fact in facts {
        for name in [
            "fact_id",
            "subject",
            "predicate",
            "object",
            "review_status",
            "source_record",
        ] {
            if !fact[name].is_string() {
                return Err(Status::data_loss("invalid stored assertion"));
            }
        }
        if query.object.as_deref().is_some_and(|object| fact["object"].as_str() != Some(object)) {
            return Err(Status::data_loss("fact service returned an assertion outside the object filter"));
        }
        if fact.get("evidence").is_none()
            || !fact["source"].is_object()
            || !fact["definition"].is_object()
        {
            return Err(Status::data_loss("invalid stored assertion"));
        }
    }
    Ok(())
}

#[tonic::async_trait]
impl FactService for FactApi {
    async fn query_facts(
        &self,
        request: Request<QueryFactsRequest>,
    ) -> Result<Response<QueryFactsResponse>, Status> {
        let query = request.into_inner();
        validate(&query)?;
        let backend = self
            .backend
            .as_ref()
            .ok_or_else(|| Status::unavailable("fact-service read access is not configured"))?;
        if query.space_id != backend.context_space_id {
            return Err(Status::permission_denied(
                "fact query scope is not configured",
            ));
        }
        let mut body = json!({"binding_id": backend.binding_id, "subject": query.subject, "predicate": query.predicate,
                              "after": query.after, "limit": query.limit});
        if let Some(object) = &query.object {
            body["object"] = json!(object);
        }
        let operation = async {
            let mut response = backend
                .client
                .post(backend.url.clone())
                .headers(backend.headers.clone())
                .json(&body)
                .send()
                .await
                .map_err(|error| {
                    if error.is_timeout() {
                        Status::deadline_exceeded("fact-service deadline")
                    } else {
                        Status::unavailable("fact service unavailable")
                    }
                })?;
            match response.status().as_u16() {
                200 => {}
                401 => {
                    return Err(Status::unauthenticated(
                        "fact service rejected authentication",
                    ));
                }
                403 => return Err(Status::permission_denied("fact service denied access")),
                400 | 422 => return Err(Status::invalid_argument("fact service rejected query")),
                413 => return Err(Status::resource_exhausted("fact page exceeds limit")),
                _ => {
                    return Err(Status::unavailable(
                        "fact service could not provide results",
                    ));
                }
            }
            if response
                .content_length()
                .is_some_and(|length| length > MAX_PAGE_BYTES as u64)
            {
                return Err(Status::resource_exhausted(
                    "fact page exceeds limit; reduce limit",
                ));
            }
            let mut bytes = Vec::new();
            while let Some(chunk) = response
                .chunk()
                .await
                .map_err(|_| Status::unavailable("fact response interrupted"))?
            {
                if bytes.len() + chunk.len() > MAX_PAGE_BYTES {
                    return Err(Status::resource_exhausted(
                        "fact page exceeds limit; reduce limit",
                    ));
                }
                bytes.extend_from_slice(&chunk);
            }
            validate_page(&bytes, &query)?;
            Ok(Response::new(QueryFactsResponse { page_json: bytes }))
        };
        tokio::time::timeout(DEADLINE, operation)
            .await
            .map_err(|_| Status::deadline_exceeded("fact-service deadline"))?
    }
}

/// Narrow local profile: no composer, scheduling or fixture-backed query RPCs.
pub async fn serve_facts(config: crate::ServerConfig, facts: FactApi) -> anyhow::Result<()> {
    ensure!(
        config.address.ip().is_loopback() && facts.enabled(),
        "facts-only mode requires a configured backend and loopback address"
    );
    tonic::transport::Server::builder()
        .add_service(crate::proto::fact_service_server::FactServiceServer::new(
            facts,
        ))
        .serve_with_shutdown(config.address, async {
            let _ = tokio::signal::ctrl_c().await;
        })
        .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};

    fn fixture(status: u16, body: String) -> (FactApi, std::thread::JoinHandle<Value>) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut bytes = Vec::new();
            let (end, length) = loop {
                let mut chunk = [0; 4096];
                let n = stream.read(&mut chunk).unwrap();
                assert!(n > 0 && bytes.len() < 16384);
                bytes.extend_from_slice(&chunk[..n]);
                if let Some(index) = bytes.windows(4).position(|v| v == b"\r\n\r\n") {
                    let headers = String::from_utf8_lossy(&bytes[..index]).to_lowercase();
                    let length: usize = headers
                        .lines()
                        .find_map(|line| line.strip_prefix("content-length: "))
                        .unwrap()
                        .parse()
                        .unwrap();
                    break (index + 4, length);
                }
            };
            while bytes.len() < end + length {
                let mut chunk = [0; 4096];
                let n = stream.read(&mut chunk).unwrap();
                assert!(n > 0);
                bytes.extend_from_slice(&chunk[..n]);
            }
            let headers = String::from_utf8_lossy(&bytes[..end]).to_lowercase();
            assert!(headers.starts_with("post /v1/facts/query "));
            assert!(headers.contains("authorization: bearer test-private-token"));
            assert!(headers.contains("x-valle-space-id: valle:public"));
            let query: Value = serde_json::from_slice(&bytes[end..end + length]).unwrap();
            let response = format!(
                "HTTP/1.1 {status} Response\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(response.as_bytes());
            query
        });
        let mut headers = HeaderMap::new();
        headers.insert(
            AUTHORIZATION,
            HeaderValue::from_static("Bearer test-private-token"),
        );
        headers.insert("x-valle-space-id", HeaderValue::from_static("valle:public"));
        (
            FactApi {
                backend: Some(Backend {
                    client: Client::builder()
                        .no_proxy()
                        .redirect(reqwest::redirect::Policy::none())
                        .timeout(DEADLINE)
                        .build()
                        .unwrap(),
                    url: Url::parse(&format!("http://{address}/v1/facts/query")).unwrap(),
                    headers,
                    context_space_id: "test-space".into(),
                    binding_id: "pinned-binding".into(),
                }),
            },
            server,
        )
    }

    fn query() -> Request<QueryFactsRequest> {
        Request::new(QueryFactsRequest {
            space_id: "test-space".into(),
            subject: Some("document:test".into()),
            predicate: Some("mentions_identifier".into()),
            object: Some("usdot:913300".into()),
            after: Some("fact:previous".into()),
            limit: 1,
        })
    }

    #[tokio::test]
    async fn forwards_only_bounded_filters_and_preserves_the_native_page() {
        let page = json!({"facts": [{"fact_id":"fact:test", "subject":"document:test", "predicate":"mentions_identifier",
            "object":"usdot:913300", "review_status":"unreviewed", "source_record":"/mentions/0", "source":{}, "definition":{},
            "evidence":{"page":1,"text":"USDOT# 913300"}}], "next_after":"fact:test"});
        let (api, server) = fixture(200, page.to_string());
        let result = api.query_facts(query()).await.unwrap().into_inner();
        assert_eq!(
            serde_json::from_slice::<Value>(&result.page_json).unwrap(),
            page
        );
        assert_eq!(
            server.join().unwrap(),
            json!({"binding_id":"pinned-binding", "subject":"document:test",
            "predicate":"mentions_identifier", "object":"usdot:913300", "after":"fact:previous", "limit":1})
        );
    }

    #[tokio::test]
    async fn rejects_scope_before_contacting_backend_and_sanitizes_errors() {
        let (api, server) = fixture(
            403,
            "PRIVATE backend detail token=test-private-token".into(),
        );
        let mut wrong_scope = query();
        wrong_scope.get_mut().space_id = "other-space".into();
        assert_eq!(
            api.query_facts(wrong_scope).await.unwrap_err().code(),
            tonic::Code::PermissionDenied
        );
        let error = api.query_facts(query()).await.unwrap_err();
        assert_eq!(error.code(), tonic::Code::PermissionDenied);
        assert!(!error.message().contains("PRIVATE"));
        assert!(!error.message().contains("test-private-token"));
        server.join().unwrap();
    }

    #[tokio::test]
    async fn rejects_large_and_malformed_backend_pages() {
        for (body, expected) in [
            (
                "x".repeat(MAX_PAGE_BYTES + 1),
                tonic::Code::ResourceExhausted,
            ),
            ("{\"facts\":\"not a page\"}".into(), tonic::Code::DataLoss),
        ] {
            let (api, server) = fixture(200, body);
            assert_eq!(api.query_facts(query()).await.unwrap_err().code(), expected);
            server.join().unwrap();
        }
    }

    #[test]
    fn restricts_operator_endpoint_and_query_bounds() {
        for url in [
            "http://127.0.0.1:1",
            "http://[::1]:1",
            "http://localhost:1/",
        ] {
            assert!(endpoint(url).is_ok());
        }
        for url in [
            "http://example.com",
            "http://127.0.0.1/query",
            "http://user@127.0.0.1",
            "http://127.0.0.1/?token=x",
            "http://127.0.0.1/#x",
        ] {
            assert!(endpoint(url).is_err());
        }
        let mut query = QueryFactsRequest {
            space_id: "test".into(),
            subject: None,
            predicate: None,
            object: None,
            after: None,
            limit: 1,
        };
        assert!(validate(&query).is_ok());
        query.limit = 51;
        assert!(validate(&query).is_err());
        query.limit = 1;
        query.subject = Some("bad\nfilter".into());
        assert!(validate(&query).is_err());
    }

    #[tokio::test]
    async fn missing_backend_fails_instead_of_returning_fixture_facts() {
        let error = FactApi::default()
            .query_facts(Request::new(QueryFactsRequest {
                space_id: "test".into(),
                limit: 1,
                ..Default::default()
            }))
            .await
            .unwrap_err();
        assert_eq!(error.code(), tonic::Code::Unavailable);
    }
}
