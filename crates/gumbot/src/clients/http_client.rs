use anyhow::{Context, Result};
use futures::StreamExt;
use gumpla_core::vanilla::gumbot_vanilla::file_vanilla::DownloadResult;
use once_cell::sync::OnceCell;
use reqwest::Client;
use sha2::{Digest, Sha256};
use std::{path::Path, time::Duration};
use tokio::{
    fs::{self, File},
    io::AsyncWriteExt,
};

static HTTP_CLIENT: OnceCell<Client> = OnceCell::new();

pub fn init_http_client() -> anyhow::Result<()> {
    let client = Client::builder()
        .user_agent("fuck-bitches-get-money/0.1 contact: cherrypimp")
        .timeout(Duration::from_secs(120))
        .pool_idle_timeout(Duration::from_secs(90))
        .pool_max_idle_per_host(2)
        .build()?;

    HTTP_CLIENT
        .set(client)
        .map_err(|_| anyhow::anyhow!("HTTP client already initialized"))?;

    Ok(())
}

pub fn get_http_client() -> &'static Client {
    HTTP_CLIENT.get().expect("HTTP client not initialized")
}

pub async fn download_streaming(
    client: &Client,
    url: &str,
    final_path: &Path,
) -> Result<DownloadResult> {
    let tmp_path = final_path.with_extension("part");

    if let Some(parent) = final_path.parent() {
        fs::create_dir_all(parent).await?;
    }

    let response = client
        .get(url)
        .send()
        .await
        .with_context(|| format!("request failed: {url}"))?
        .error_for_status()
        .with_context(|| format!("bad status for: {url}"))?;

    let mut file = File::create(&tmp_path)
        .await
        .with_context(|| format!("failed to create temp file: {}", tmp_path.display()))?;

    let mut hasher = Sha256::new();
    let mut bytes: u64 = 0;
    let mut stream = response.bytes_stream();

    while let Some(chunk) = stream.next().await {
        let chunk = chunk.with_context(|| format!("stream error while downloading: {url}"))?;
        hasher.update(&chunk);
        bytes += chunk.len() as u64;
        file.write_all(&chunk)
            .await
            .with_context(|| format!("failed writing chunk to: {}", tmp_path.display()))?;
    }

    file.flush().await?;
    drop(file);

    fs::rename(&tmp_path, final_path).await.with_context(|| {
        format!(
            "failed to rename {} to {}",
            tmp_path.display(),
            final_path.display()
        )
    })?;

    let sha256 = format!("{:x}", hasher.finalize());
    Ok(DownloadResult { bytes, sha256 })
}
