use crate::frame::CaptureFrame;
use crate::service::artifact::{ArtifactIngestService, ArtifactStart};
use crate::session::CaptureState;
use anyhow::{Context, Result, anyhow};
use serde::Deserialize;
use tokio::io::{AsyncRead, AsyncReadExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tracing::{info, warn};

const MAX_FRAME_BYTES: u32 = 16 * 1024 * 1024;
const MAX_ARTIFACT_HEADER_BYTES: u32 = 64 * 1024;
const ARTIFACT_CHUNK_BYTES: usize = 1024 * 1024;

pub struct CaptureServer {
    addr: String,
    state: CaptureState,
}

impl CaptureServer {
    pub fn new(addr: impl Into<String>, state: CaptureState) -> Self {
        Self {
            addr: addr.into(),
            state,
        }
    }

    pub async fn run(self) -> Result<()> {
        let listener = TcpListener::bind(&self.addr).await?;
        info!(addr=%self.addr, "gumpla capture server listening");

        loop {
            let (stream, peer) = listener.accept().await?;
            let state = self.state.clone();
            info!(%peer, "capture connection accepted");

            tokio::spawn(async move {
                if let Err(err) = handle_capture_connection(stream, state).await {
                    warn!(%peer, error=%err, "capture connection failed");
                }
            });
        }
    }
}

pub struct ArtifactServer {
    addr: String,
    service: ArtifactIngestService,
}

impl ArtifactServer {
    pub fn new(addr: impl Into<String>, service: ArtifactIngestService) -> Self {
        Self {
            addr: addr.into(),
            service,
        }
    }

    pub async fn run(self) -> Result<()> {
        let listener = TcpListener::bind(&self.addr).await?;
        info!(addr=%self.addr, "gumpla artifact server listening");

        loop {
            let (stream, peer) = listener.accept().await?;
            let service = self.service.clone();
            info!(%peer, "artifact connection accepted");

            tokio::spawn(async move {
                if let Err(err) = handle_artifact_connection(stream, service).await {
                    warn!(%peer, error=%err, "artifact connection failed");
                }
            });
        }
    }
}

#[derive(Debug, Deserialize)]
struct ArtifactUploadRequest {
    source_id: String,
    artifact_kind: String,
    filename: String,

    #[serde(default = "default_content_type")]
    content_type: String,

    #[serde(default)]
    config_hash: Option<String>,
}

fn default_content_type() -> String {
    "application/octet-stream".to_string()
}

async fn handle_capture_connection(stream: TcpStream, state: CaptureState) -> Result<()> {
    let mut reader = BufReader::new(stream);

    loop {
        let frame = match read_frame(&mut reader).await {
            Ok(Some(frame)) => frame,
            Ok(None) => return Ok(()),
            Err(err) => return Err(err),
        };

        state.handle_frame(frame).await?;
    }
}

/// Artifact ingest protocol, intentionally separate from the gomitm frame protocol:
///
///   4 bytes: big-endian JSON header length
///   N bytes: UTF-8 JSON ArtifactUploadRequest
///   remaining stream bytes until EOF: raw artifact body
///
/// This gives big/structured files a clean lane without teaching gomitm about them.
async fn handle_artifact_connection(
    mut stream: TcpStream,
    service: ArtifactIngestService,
) -> Result<()> {
    let mut len_buf = [0u8; 4];
    stream
        .read_exact(&mut len_buf)
        .await
        .context("read artifact header length")?;

    let header_len = u32::from_be_bytes(len_buf);
    if header_len == 0 {
        return Err(anyhow!("empty artifact header"));
    }
    if header_len > MAX_ARTIFACT_HEADER_BYTES {
        return Err(anyhow!("artifact header too large: {header_len}"));
    }

    let mut header = vec![0u8; header_len as usize];
    stream
        .read_exact(&mut header)
        .await
        .context("read artifact header")?;

    let req = serde_json::from_slice::<ArtifactUploadRequest>(&header)
        .context("decode artifact upload header json")?;

    let handle = service.start(ArtifactStart {
        source_id: req.source_id.clone(),
        artifact_kind: req.artifact_kind.clone(),
        filename: req.filename.clone(),
        content_type: req.content_type.clone(),
        config_hash: req.config_hash.clone(),
    })?;

    let result = async {
        let mut buf = vec![0u8; ARTIFACT_CHUNK_BYTES];
        loop {
            let n = stream.read(&mut buf).await.context("read artifact chunk")?;
            if n == 0 {
                break;
            }

            service.write_chunk(&handle.upload_id, &buf[..n])?;
        }

        service.finish(&handle.upload_id).await
    }
    .await;

    match result {
        Ok(completed) => {
            info!(
                source_id=%completed.source_id,
                artifact_kind=%completed.artifact_kind,
                object_key=%completed.object_key,
                bytes=completed.size_bytes,
                sha256=%completed.sha256,
                "artifact uploaded"
            );
            Ok(())
        }
        Err(err) => {
            let _ = service.abort(&handle.upload_id);
            Err(err)
        }
    }
}

async fn read_frame<R>(reader: &mut R) -> Result<Option<CaptureFrame>>
where
    R: AsyncRead + Unpin,
{
    let mut len_buf = [0u8; 4];

    match reader.read_exact(&mut len_buf).await {
        Ok(_) => {}
        Err(err) if err.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(err) => return Err(err.into()),
    }

    let len = u32::from_be_bytes(len_buf);
    if len == 0 {
        return Err(anyhow!("empty frame"));
    }
    if len > MAX_FRAME_BYTES {
        return Err(anyhow!("frame too large: {len}"));
    }

    let mut buf = vec![0u8; len as usize];
    reader.read_exact(&mut buf).await?;

    let frame =
        serde_json::from_slice::<CaptureFrame>(&buf).context("decode capture frame json")?;
    Ok(Some(frame))
}
