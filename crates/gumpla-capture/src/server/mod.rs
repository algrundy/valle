use crate::frame::CaptureFrame;
use crate::session::CaptureState;
use anyhow::{Context, Result, anyhow};
use tokio::io::{AsyncRead, AsyncReadExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tracing::{info, warn};

const MAX_FRAME_BYTES: u32 = 16 * 1024 * 1024;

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
                if let Err(err) = handle_connection(stream, state).await {
                    warn!(%peer, error=%err, "capture connection failed");
                }
            });
        }
    }
}

async fn handle_connection(stream: TcpStream, state: CaptureState) -> Result<()> {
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
