//! Black-box MCP client talking to the actual valle-mcp executable and a test
//! VAPI transport. Test catalog data is intentionally confined to this file.
use serde_json::{Value, json};
use std::{
    process::Stdio,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::TcpListener,
    process::{ChildStdin, ChildStdout, Command},
    sync::oneshot,
};
use tokio_stream::wrappers::TcpListenerStream;
use tonic::{Request, Response, Status, transport::Server};
use wallace::proto::{
    self as p,
    composer_service_server::{ComposerService, ComposerServiceServer},
};

#[derive(Clone, Default)]
struct CatalogService {
    calls: Arc<AtomicUsize>,
    rejected_operations: Arc<AtomicUsize>,
    mode: Arc<AtomicUsize>,
    observed: Arc<Mutex<Vec<(String, String)>>>,
}

#[tonic::async_trait]
impl ComposerService for CatalogService {
    async fn get_catalog(
        &self,
        request: Request<p::GetCatalogRequest>,
    ) -> Result<Response<p::Catalog>, Status> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let authorization = request
            .metadata()
            .get("authorization")
            .and_then(|value| value.to_str().ok())
            .unwrap_or("")
            .to_owned();
        self.observed
            .lock()
            .unwrap()
            .push((request.get_ref().space_id.clone(), authorization));
        if self.mode.load(Ordering::SeqCst) == 1 {
            return Err(Status::permission_denied(
                "PRIVATE UPSTREAM DETAIL token=TEST_SECRET",
            ));
        }
        if self.mode.load(Ordering::SeqCst) == 3 {
            return Ok(Response::new(p::Catalog {
                entries: vec![p::CatalogEntry {
                    summary: "x".repeat(1024 * 1024),
                    ..Default::default()
                }],
                ..Default::default()
            }));
        }
        if self.mode.load(Ordering::SeqCst) == 2 {
            tokio::time::sleep(Duration::from_secs(7)).await;
        }
        Ok(Response::new(p::Catalog {
            entries: vec![p::CatalogEntry {
                r#ref: "test/recording-reader".into(),
                label: "Test recording reader".into(),
                summary: "Test-only existing capability projection".into(),
                kind: p::SymbolKind::Extractor as i32,
                available: true,
                version: "1.0.0".into(),
                tags: vec!["pack:test-pack".into()],
                produces: vec![p::Port {
                    name: "records".into(),
                    carries: "test.record.v1".into(),
                    ..Default::default()
                }],
                ..Default::default()
            }],
            catalog_digest: "test-catalog-digest".into(),
        }))
    }
    async fn load_composition(
        &self,
        _: Request<p::LoadCompositionRequest>,
    ) -> Result<Response<p::CompositionDocument>, Status> {
        self.rejected_operations.fetch_add(1, Ordering::SeqCst);
        Err(Status::unimplemented("outside MCP discovery scope"))
    }
    async fn save_composition(
        &self,
        _: Request<p::SaveCompositionRequest>,
    ) -> Result<Response<p::SaveCompositionResponse>, Status> {
        self.rejected_operations.fetch_add(1, Ordering::SeqCst);
        Err(Status::unimplemented("outside MCP discovery scope"))
    }
    async fn plan_composition(
        &self,
        _: Request<p::PlanCompositionRequest>,
    ) -> Result<Response<p::CompositionPlan>, Status> {
        self.rejected_operations.fetch_add(1, Ordering::SeqCst);
        Err(Status::unimplemented("outside MCP discovery scope"))
    }
    async fn commit_composition(
        &self,
        _: Request<p::CommitCompositionRequest>,
    ) -> Result<Response<p::CommitReceipt>, Status> {
        self.rejected_operations.fetch_add(1, Ordering::SeqCst);
        Err(Status::unimplemented("outside MCP discovery scope"))
    }
    async fn get_composition_submission(
        &self,
        _: Request<p::GetCompositionSubmissionRequest>,
    ) -> Result<Response<p::CompositionSubmission>, Status> {
        self.rejected_operations.fetch_add(1, Ordering::SeqCst);
        Err(Status::unimplemented("outside MCP discovery scope"))
    }
    async fn list_deployed_systems(
        &self,
        _: Request<p::ListDeployedSystemsRequest>,
    ) -> Result<Response<p::ListDeployedSystemsResponse>, Status> {
        self.rejected_operations.fetch_add(1, Ordering::SeqCst);
        Err(Status::unimplemented("outside MCP discovery scope"))
    }
    async fn list_templates(
        &self,
        _: Request<p::ListTemplatesRequest>,
    ) -> Result<Response<p::ListTemplatesResponse>, Status> {
        self.rejected_operations.fetch_add(1, Ordering::SeqCst);
        Err(Status::unimplemented("outside MCP discovery scope"))
    }
    async fn apply_template(
        &self,
        _: Request<p::ApplyTemplateRequest>,
    ) -> Result<Response<p::ApplyTemplateResponse>, Status> {
        self.rejected_operations.fetch_add(1, Ordering::SeqCst);
        Err(Status::unimplemented("outside MCP discovery scope"))
    }
    async fn read_template_parameters(
        &self,
        _: Request<p::ReadTemplateParametersRequest>,
    ) -> Result<Response<p::ReadTemplateParametersResponse>, Status> {
        self.rejected_operations.fetch_add(1, Ordering::SeqCst);
        Err(Status::unimplemented("outside MCP discovery scope"))
    }
}

struct McpClient {
    input: ChildStdin,
    output: BufReader<ChildStdout>,
}
impl McpClient {
    async fn write(&mut self, value: Value) {
        let mut line = serde_json::to_vec(&value).unwrap();
        line.push(b'\n');
        self.input.write_all(&line).await.unwrap();
        self.input.flush().await.unwrap();
    }
    async fn request(&mut self, id: u32, method: &str, params: Value) -> Value {
        self.write(json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}))
            .await;
        tokio::time::timeout(Duration::from_secs(12), async {
            loop {
                let mut line = String::new();
                assert_ne!(
                    self.output.read_line(&mut line).await.unwrap(),
                    0,
                    "MCP stdout closed"
                );
                // Any non-JSON logging on stdout is a protocol failure.
                let response: Value = serde_json::from_str(&line).expect("only JSON-RPC on stdout");
                if response.get("id") == Some(&json!(id)) {
                    return response;
                }
            }
        })
        .await
        .expect("bounded MCP response")
    }
}

#[tokio::test]
async fn stdio_handshake_catalog_bounds_errors_and_scope_reach_real_grpc_transport() {
    let service = CatalogService::default();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let (stop_tx, stop_rx) = oneshot::channel();
    let server_service = service.clone();
    let server = tokio::spawn(async move {
        Server::builder()
            .add_service(ComposerServiceServer::new(server_service))
            .serve_with_incoming_shutdown(TcpListenerStream::new(listener), async {
                let _ = stop_rx.await;
            })
            .await
            .unwrap();
    });
    let mut child = Command::new(env!("CARGO_BIN_EXE_valle-mcp"))
        .env("VALLE_MCP_VAPI_URL", format!("http://{address}"))
        .env("VALLE_MCP_SPACE_ID", "case-a")
        .env("VALLE_MCP_BEARER_TOKEN", "TEST_SECRET")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let mut client = McpClient {
        input: child.stdin.take().unwrap(),
        output: BufReader::new(child.stdout.take().unwrap()),
    };
    let init = client.request(1, "initialize", json!({"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"valle-integration-test","version":"1"}})).await;
    assert_eq!(init["result"]["serverInfo"]["name"], "valle-mcp");
    client
        .write(json!({"jsonrpc":"2.0","method":"notifications/initialized"}))
        .await;
    let tools = client.request(2, "tools/list", json!({})).await;
    let tools = tools["result"]["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 1);
    assert_eq!(tools[0]["name"], "valle_list_capabilities");
    assert_eq!(tools[0]["annotations"]["readOnlyHint"], true);
    assert_eq!(tools[0]["inputSchema"]["additionalProperties"], false);
    assert_eq!(
        tools[0]["inputSchema"]["properties"]["limit"]["maximum"],
        50
    );
    let result = client
        .request(
            3,
            "tools/call",
            json!({"name":"valle_list_capabilities","arguments":{"query":"recording","limit":1}}),
        )
        .await;
    let result = &result["result"];
    assert_eq!(result["isError"], false);
    assert_eq!(
        result["structuredContent"]["catalog_digest"],
        "test-catalog-digest"
    );
    assert_eq!(
        result["structuredContent"]["capabilities"][0]["outputs"][0]["contract"],
        "test.record.v1"
    );
    assert_eq!(
        result["structuredContent"]["pack_ids_in_catalog"],
        json!(["test-pack"])
    );
    assert_eq!(
        service.observed.lock().unwrap().as_slice(),
        &[("case-a".into(), "Bearer TEST_SECRET".into())]
    );
    let invalid = client
        .request(
            4,
            "tools/call",
            json!({"name":"valle_list_capabilities","arguments":{"limit":51}}),
        )
        .await;
    assert_eq!(invalid["result"]["isError"], true);
    assert_eq!(service.calls.load(Ordering::SeqCst), 1);
    let scope = client
        .request(
            5,
            "tools/call",
            json!({"name":"valle_list_capabilities","arguments":{"space_id":"case-b"}}),
        )
        .await;
    assert!(scope.get("error").is_some() || scope["result"]["isError"] == true);
    assert_eq!(service.calls.load(Ordering::SeqCst), 1);
    let unavailable_tool = client
        .request(
            6,
            "tools/call",
            json!({"name":"valle_query_facts","arguments":{}}),
        )
        .await;
    assert!(
        unavailable_tool.get("error").is_some() || unavailable_tool["result"]["isError"] == true
    );
    assert_eq!(service.calls.load(Ordering::SeqCst), 1);
    service.mode.store(1, Ordering::SeqCst);
    let denied = client
        .request(
            7,
            "tools/call",
            json!({"name":"valle_list_capabilities","arguments":{}}),
        )
        .await;
    assert_eq!(denied["result"]["isError"], true);
    assert_eq!(
        denied["result"]["structuredContent"]["error"]["code"],
        "permission_denied"
    );
    assert!(!denied.to_string().contains("TEST_SECRET"));
    assert!(!denied.to_string().contains("PRIVATE UPSTREAM"));
    service.mode.store(2, Ordering::SeqCst);
    let deadline = client
        .request(
            8,
            "tools/call",
            json!({"name":"valle_list_capabilities","arguments":{}}),
        )
        .await;
    assert_eq!(deadline["result"]["isError"], true);
    assert_eq!(
        deadline["result"]["structuredContent"]["error"]["code"],
        "deadline_exceeded"
    );
    assert_eq!(service.calls.load(Ordering::SeqCst), 3, "no implicit retry");
    assert_eq!(
        service.rejected_operations.load(Ordering::SeqCst),
        0,
        "no deployment, mutation or unrelated RPC"
    );
    service.mode.store(3, Ordering::SeqCst);
    let oversized = client
        .request(
            9,
            "tools/call",
            json!({"name":"valle_list_capabilities","arguments":{}}),
        )
        .await;
    assert_eq!(oversized["result"]["isError"], true);
    assert_eq!(
        oversized["result"]["structuredContent"]["error"]["code"],
        "response_limit"
    );
    let _ = stop_tx.send(());
    tokio::time::timeout(Duration::from_secs(4), server)
        .await
        .unwrap()
        .unwrap();
    let offline = client
        .request(
            10,
            "tools/call",
            json!({"name":"valle_list_capabilities","arguments":{}}),
        )
        .await;
    assert_eq!(offline["result"]["isError"], true);
    assert_eq!(
        offline["result"]["structuredContent"]["error"]["code"],
        "backend_unavailable"
    );
    assert_eq!(service.calls.load(Ordering::SeqCst), 4);
    drop(client);
    let exit = tokio::time::timeout(Duration::from_secs(4), child.wait())
        .await
        .unwrap()
        .unwrap();
    assert!(exit.success());
}
