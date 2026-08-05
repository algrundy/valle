use std::{env, path::PathBuf, sync::Arc};

use anyhow::{Context, Result, bail};
use chrono::Utc;
use gum_ner::{ExtractionInput, OnnxExtractionEngine, OnnxNerConfig, TextSegment};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
};

#[tokio::main]
async fn main() -> Result<()> {
    let config = RuntimeConfig::from_env()?;

    let engine = Arc::new(OnnxExtractionEngine::new(OnnxNerConfig {
        model_dir: config.model_dir.clone(),
        max_length: config.max_length,
        score_threshold: config.score_threshold,
    })?);

    let listener = TcpListener::bind(&config.bind)
        .await
        .with_context(|| format!("bind gumpla-ner daemon to {}", config.bind))?;

    eprintln!("gumpla-ner ONNX daemon listening on http://{}", config.bind);
    eprintln!("POST raw text to /extract");

    loop {
        let (stream, peer) = listener.accept().await.context("accept TCP connection")?;
        let engine = Arc::clone(&engine);

        tokio::spawn(async move {
            if let Err(err) = handle_connection(stream, engine).await {
                eprintln!("gumpla-ner request error from {peer}: {err:#}");
            }
        });
    }
}

async fn handle_connection(mut stream: TcpStream, engine: Arc<OnnxExtractionEngine>) -> Result<()> {
    let request = read_http_request(&mut stream).await?;

    if request.method != "POST" || request.path != "/extract" {
        write_response(
            &mut stream,
            404,
            "application/json",
            br#"{"error":"POST raw text to /extract"}"#,
        )
        .await?;
        return Ok(());
    }

    let text = String::from_utf8(request.body).context("request body must be UTF-8 text")?;

    let now = Utc::now();
    let document_id = format!(
        "document:tcp:{}",
        now.timestamp_nanos_opt().unwrap_or_default()
    );

    let input = ExtractionInput {
        artifact_id: "artifact:tcp".to_string(),
        document_id,
        source_id: Some("tcp".to_string()),
        observed_at: now,
        segments: vec![TextSegment {
            segment_id: "segment:0".to_string(),
            text,
            evidence_ref: "tcp:body".to_string(),
            properties_json: serde_json::json!({
                "transport": "tcp_http",
                "backend": "onnx",
            }),
        }],
    };

    let rows = engine.extract(input).await?;
    let response = serde_json::to_vec_pretty(&rows).context("serialize extraction response")?;

    eprintln!("--- gumpla-ner ONNX extraction result ---");
    eprintln!("{}", String::from_utf8_lossy(&response));
    eprintln!("--- end extraction result ---");

    write_response(&mut stream, 200, "application/json", &response).await?;
    Ok(())
}

#[derive(Debug)]
struct RuntimeConfig {
    bind: String,
    model_dir: PathBuf,
    max_length: usize,
    score_threshold: f32,
}

impl RuntimeConfig {
    fn from_env() -> Result<Self> {
        let bind = env::var("GUMPLA_NER_BIND").unwrap_or_else(|_| "0.0.0.0:7777".to_string());

        let model_dir = env::var("GUMPLA_NER_MODEL_DIR")
            .map(PathBuf::from)
            .context("GUMPLA_NER_MODEL_DIR is required for ONNX daemon")?;

        let max_length = env::var("GUMPLA_NER_MAX_LENGTH")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(512);

        let score_threshold = env::var("GUMPLA_NER_SCORE_THRESHOLD")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(0.70);

        require_file(model_dir.join("model.onnx"))?;
        require_file(model_dir.join("tokenizer.json"))?;
        require_file(model_dir.join("config.json"))?;

        Ok(Self {
            bind,
            model_dir,
            max_length,
            score_threshold,
        })
    }
}

fn require_file(path: PathBuf) -> Result<()> {
    if !path.is_file() {
        bail!("required NER model file does not exist: {}", path.display());
    }
    Ok(())
}

#[derive(Debug)]
struct HttpRequest {
    method: String,
    path: String,
    body: Vec<u8>,
}

async fn read_http_request(stream: &mut TcpStream) -> Result<HttpRequest> {
    let mut buffer = Vec::with_capacity(8192);
    let mut temp = [0u8; 4096];

    loop {
        let n = stream.read(&mut temp).await.context("read request")?;
        if n == 0 {
            break;
        }

        buffer.extend_from_slice(&temp[..n]);

        if find_header_end(&buffer).is_some() {
            break;
        }

        if buffer.len() > 1024 * 1024 {
            bail!("request headers too large");
        }
    }

    let header_end = find_header_end(&buffer).context("malformed HTTP request: no header end")?;
    let header_bytes = &buffer[..header_end];
    let header_text = std::str::from_utf8(header_bytes).context("request headers must be UTF-8")?;

    let mut lines = header_text.lines();
    let request_line = lines.next().context("missing request line")?;
    let mut request_parts = request_line.split_whitespace();
    let method = request_parts.next().unwrap_or_default().to_string();
    let path = request_parts.next().unwrap_or_default().to_string();

    let mut content_length = 0usize;
    for line in lines {
        let Some((name, value)) = line.split_once(':') else {
            continue;
        };
        if name.eq_ignore_ascii_case("content-length") {
            content_length = value
                .trim()
                .parse()
                .context("parse Content-Length header")?;
        }
    }

    let body_start = header_end + 4;
    while buffer.len() < body_start + content_length {
        let n = stream.read(&mut temp).await.context("read request body")?;
        if n == 0 {
            break;
        }
        buffer.extend_from_slice(&temp[..n]);
    }

    let available = buffer.len().saturating_sub(body_start);
    if available < content_length {
        bail!("incomplete request body: expected {content_length} bytes, got {available}");
    }

    let body = buffer[body_start..body_start + content_length].to_vec();

    Ok(HttpRequest { method, path, body })
}

fn find_header_end(buffer: &[u8]) -> Option<usize> {
    buffer.windows(4).position(|window| window == b"\r\n\r\n")
}

async fn write_response(
    stream: &mut TcpStream,
    status: u16,
    content_type: &str,
    body: &[u8],
) -> Result<()> {
    let reason = match status {
        200 => "OK",
        400 => "Bad Request",
        404 => "Not Found",
        500 => "Internal Server Error",
        _ => "OK",
    };

    let header = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );

    stream.write_all(header.as_bytes()).await?;
    stream.write_all(body).await?;
    stream.shutdown().await?;
    Ok(())
}
