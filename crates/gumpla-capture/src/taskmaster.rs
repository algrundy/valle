use anyhow::{Context, Result};
use gumpla_core::task::TaskMessage;
use tokio::io::AsyncWriteExt;
use tokio::net::UnixStream;
use tracing::warn;

#[derive(Debug, Clone)]
pub struct TaskmasterClient {
    socket_path: Option<String>,
}

impl TaskmasterClient {
    pub fn disabled() -> Self {
        Self { socket_path: None }
    }

    pub fn unix(socket_path: impl Into<String>) -> Self {
        Self {
            socket_path: Some(socket_path.into()),
        }
    }

    pub async fn send(&self, msg: TaskMessage) -> Result<()> {
        let Some(socket_path) = &self.socket_path else {
            return Ok(());
        };

        let mut stream = UnixStream::connect(socket_path)
            .await
            .with_context(|| format!("connect taskmaster socket {socket_path}"))?;

        let mut line = serde_json::to_vec(&msg)?;
        line.push(b'\n');
        stream.write_all(&line).await?;
        stream.shutdown().await?;
        Ok(())
    }

    pub async fn send_best_effort(&self, msg: TaskMessage) {
        if let Err(err) = self.send(msg).await {
            warn!(error=%err, "failed to notify taskmaster");
        }
    }
}
