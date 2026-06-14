use crate::clickhouse::ClickHouse;
use crate::handlers::handle_message;
use crate::protocol::TaskMessage;
use crate::state::TaskmasterState;
use anyhow::{Context, Result};
use std::path::Path;
use std::os::unix::fs::FileTypeExt;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::net::{UnixListener, UnixStream};
use tracing::{error, info, warn};

#[derive(Debug, Clone)]
pub struct TaskmasterConfig {
    pub socket_path: String,
    pub clickhouse_url: Option<String>,
    pub clickhouse_database: String,
    pub source_config_dir: String,
}

pub struct Taskmaster {
    cfg: TaskmasterConfig,
}

impl Taskmaster {
    pub fn new(cfg: TaskmasterConfig) -> Self {
        Self { cfg }
    }

    pub async fn run(self) -> Result<()> {
        remove_stale_socket(&self.cfg.socket_path).await?;

        let listener = UnixListener::bind(&self.cfg.socket_path)
            .with_context(|| format!("bind unix socket {}", self.cfg.socket_path))?;

        let state = TaskmasterState {
            clickhouse: ClickHouse::new(
                self.cfg.clickhouse_url.clone(),
                self.cfg.clickhouse_database.clone(),
            ),
            source_config_dir: self.cfg.source_config_dir.clone().into(),
        };

        info!(socket=%self.cfg.socket_path, "gumpla-taskmaster listening");

        loop {
            let (stream, _) = listener.accept().await?;
            let state = state.clone();
            tokio::spawn(async move {
                if let Err(err) = handle_connection(state, stream).await {
                    error!(error=%err, "taskmaster connection failed");
                }
            });
        }
    }
}

async fn handle_connection(state: TaskmasterState, stream: UnixStream) -> Result<()> {
    let mut lines = BufReader::new(stream).lines();

    while let Some(line) = lines.next_line().await? {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }

        let msg: TaskMessage = serde_json::from_str(line)
            .with_context(|| format!("decode taskmaster message: {line}"))?;

        if let Err(err) = handle_message(&state, msg).await {
            warn!(error=%err, "task message handler failed");
        }
    }

    Ok(())
}

async fn remove_stale_socket(path: &str) -> Result<()> {
    let path = Path::new(path);
    if !path.exists() {
        return Ok(());
    }

    let meta = tokio::fs::metadata(path).await?;
    if meta.file_type().is_socket() {
        tokio::fs::remove_file(path).await?;
    }
    Ok(())
}
