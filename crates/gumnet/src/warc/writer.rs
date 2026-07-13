use crate::frame::Headers;
use crate::session::CompletedFlow;
use crate::uploader::ObjectStorageUploader;
use anyhow::{Context, Result, anyhow};
use chrono::{DateTime, Utc};
use flate2::Compression;
use flate2::write::GzEncoder;
use sha2::{Digest, Sha256};
use std::fs::{self, File};
use std::io::{BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;
use tracing::{info, warn};
use uuid::Uuid;

#[derive(Debug, Clone)]
pub struct WarcWriterConfig {
    /// Local scratch directory. Completed WARCs are uploaded then deleted.
    pub work_dir: PathBuf,

    /// Object storage bucket.
    pub bucket: String,

    /// Object key prefix, e.g. "warcs/live".
    pub prefix: String,

    /// Roll after this many compressed bytes, but only after a completed flow.
    pub max_warc_bytes: u64,

    /// Roll an open WARC if no flow has been written for this duration.
    pub idle_roll_after: Duration,
}

#[derive(Debug, Clone)]
pub struct WarcWriteReceipt {
    pub object_key: String,
    pub request_record_id: String,
    pub response_record_id: String,
    pub bytes_written: u64,
}

#[derive(Debug, Clone)]
pub struct WarcCompleted {
    pub bucket: String,
    pub object_key: String,
    pub size_bytes: u64,
    pub sha256: String,
    pub flow_count: u64,
}

pub struct WarcWriter {
    cfg: WarcWriterConfig,
    uploader: ObjectStorageUploader,

    part: u64,
    current_path: Option<PathBuf>,
    current_object_key: Option<String>,
    current_file: Option<BufWriter<File>>,
    current_bytes: u64,
    current_flow_count: u64,
    current_last_write: Option<DateTime<Utc>>,
}

impl WarcWriter {
    pub fn new(cfg: WarcWriterConfig, uploader: ObjectStorageUploader) -> Result<Self> {
        fs::create_dir_all(&cfg.work_dir)
            .with_context(|| format!("create warc work dir {}", cfg.work_dir.display()))?;

        Ok(Self {
            cfg,
            uploader,
            part: 0,
            current_path: None,
            current_object_key: None,
            current_file: None,
            current_bytes: 0,
            current_flow_count: 0,
            current_last_write: None,
        })
    }

    /// Recover local WARCs left behind by a previous crash.
    ///
    /// This uploads any `*.warc.gz` files in work_dir, deletes them after successful upload,
    /// then starts future rolls fresh. This should be called once at startup before accepting flows.
    pub async fn recover_orphaned_warcs(&self) -> Result<Vec<WarcCompleted>> {
        let mut completed = Vec::new();

        for entry in fs::read_dir(&self.cfg.work_dir)
            .with_context(|| format!("scan warc work dir {}", self.cfg.work_dir.display()))?
        {
            let entry = entry?;
            let path = entry.path();

            if !is_warc_gz(&path) {
                continue;
            }

            let object_key = self.object_key_for_existing_path(&path)?;
            let completed_warc = self.upload_and_delete(&path, object_key, 0).await?;
            warn!(
                object_key=%completed_warc.object_key,
                bytes=completed_warc.size_bytes,
                "recovered orphaned warc"
            );
            completed.push(completed_warc);
        }

        Ok(completed)
    }

    pub async fn write_flow(&mut self, flow: &CompletedFlow) -> Result<WarcWriteReceipt> {
        if flow.url.is_empty() {
            return Err(anyhow!("flow {} missing url", flow.flow_id));
        }

        self.ensure_open()?;

        let request = build_request_record(flow)?;
        let response = build_response_record(flow)?;

        let object_key = self
            .current_object_key
            .as_ref()
            .context("warc object key is not set")?
            .clone();

        let written = {
            let file = self
                .current_file
                .as_mut()
                .context("warc file is not open")?;

            let before = self.current_bytes;
            let request_len = write_gzip_member(file, &request)?;
            let response_len = write_gzip_member(file, &response)?;
            self.current_bytes += request_len + response_len;
            self.current_flow_count += 1;
            self.current_last_write = Some(Utc::now());
            self.current_bytes - before
        };

        info!(
            session=%flow.session_id,
            flow=%flow.flow_id,
            url=%flow.url,
            object_key=%object_key,
            bytes=written,
            "warc wrote flow"
        );

        if self.should_roll_by_size() {
            if let Some(done) = self.roll().await? {
                info!(
                    object_key=%done.object_key,
                    bytes=done.size_bytes,
                    flows=done.flow_count,
                    "warc rolled by size"
                );
            }
        }

        Ok(WarcWriteReceipt {
            object_key,
            request_record_id: request.record_id,
            response_record_id: response.record_id,
            bytes_written: written,
        })
    }

    /// Called by an external timer. Rolls open WARC if it has been idle long enough.
    pub async fn roll_if_idle(&mut self) -> Result<Option<WarcCompleted>> {
        if self.current_file.is_none() || self.cfg.idle_roll_after.is_zero() {
            return Ok(None);
        }

        let Some(last_write) = self.current_last_write else {
            return Ok(None);
        };

        let idle_for = Utc::now()
            .signed_duration_since(last_write)
            .to_std()
            .unwrap_or_default();

        if idle_for >= self.cfg.idle_roll_after {
            let completed = self.roll().await?;
            if let Some(done) = &completed {
                info!(
                    object_key=%done.object_key,
                    bytes=done.size_bytes,
                    flows=done.flow_count,
                    ?idle_for,
                    "warc rolled by idle timeout"
                );
            }
            return Ok(completed);
        }

        Ok(None)
    }

    pub async fn close(&mut self) -> Result<Option<WarcCompleted>> {
        self.roll().await
    }

    fn ensure_open(&mut self) -> Result<()> {
        if self.current_file.is_none() {
            self.open_new_part()?;
        }
        Ok(())
    }

    fn open_new_part(&mut self) -> Result<()> {
        let stamp = Utc::now().format("%Y%m%dT%H%M%SZ");
        let filename = format!(
            "{}-{}-{:05}.warc.gz",
            safe_name(&self.cfg.prefix),
            stamp,
            self.part
        );
        let path = self.cfg.work_dir.join(&filename);
        let object_key = join_object_key(&self.cfg.prefix, &filename);
        let file =
            File::create(&path).with_context(|| format!("create warc {}", path.display()))?;

        self.current_path = Some(path.clone());
        self.current_object_key = Some(object_key.clone());
        self.current_file = Some(BufWriter::new(file));
        self.current_bytes = 0;
        self.current_flow_count = 0;
        self.current_last_write = None;

        info!(path=%path.display(), object_key=%object_key, "warc open");
        Ok(())
    }

    fn should_roll_by_size(&self) -> bool {
        self.cfg.max_warc_bytes > 0 && self.current_bytes >= self.cfg.max_warc_bytes
    }

    async fn roll(&mut self) -> Result<Option<WarcCompleted>> {
        let Some(mut file) = self.current_file.take() else {
            return Ok(None);
        };

        file.flush()?;
        drop(file);

        let path = self
            .current_path
            .take()
            .context("warc path missing during roll")?;
        let object_key = self
            .current_object_key
            .take()
            .context("warc object key missing during roll")?;
        let flow_count = self.current_flow_count;

        self.current_bytes = 0;
        self.current_flow_count = 0;
        self.current_last_write = None;
        self.part += 1;

        let completed = self
            .upload_and_delete(&path, object_key, flow_count)
            .await?;
        info!(object_key=%completed.object_key, bytes=completed.size_bytes, "warc uploaded and local temp deleted");

        Ok(Some(completed))
    }

    async fn upload_and_delete(
        &self,
        path: &Path,
        object_key: String,
        flow_count: u64,
    ) -> Result<WarcCompleted> {
        let size_bytes = fs::metadata(path)
            .with_context(|| format!("stat warc {}", path.display()))?
            .len();

        let sha256 = sha256_file(path)?;

        self.uploader
            .upload_file(&object_key, path, "application/warc+gzip")
            .await
            .with_context(|| format!("upload warc {}", path.display()))?;

        fs::remove_file(path)
            .with_context(|| format!("delete uploaded warc {}", path.display()))?;

        Ok(WarcCompleted {
            bucket: self.cfg.bucket.clone(),
            object_key,
            size_bytes,
            sha256,
            flow_count,
        })
    }

    fn object_key_for_existing_path(&self, path: &Path) -> Result<String> {
        let filename = path
            .file_name()
            .and_then(|s| s.to_str())
            .ok_or_else(|| anyhow!("invalid warc filename: {}", path.display()))?;

        Ok(join_object_key(&self.cfg.prefix, filename))
    }
}

#[derive(Debug)]
struct WarcRecordBytes {
    record_id: String,
    bytes: Vec<u8>,
}

fn build_request_record(flow: &CompletedFlow) -> Result<WarcRecordBytes> {
    let block = build_http_request_block(flow);
    build_warc_record(
        "request",
        &flow.url,
        "application/http; msgtype=request",
        block,
    )
}

fn build_response_record(flow: &CompletedFlow) -> Result<WarcRecordBytes> {
    let block = build_http_response_block(flow);
    build_warc_record(
        "response",
        &flow.url,
        "application/http; msgtype=response",
        block,
    )
}

fn build_warc_record(
    warc_type: &str,
    target_uri: &str,
    content_type: &str,
    block: Vec<u8>,
) -> Result<WarcRecordBytes> {
    let record_id = format!("<urn:uuid:{}>", Uuid::new_v4());
    let now = Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    let payload_digest = sha256_hex(&block);
    let block_digest = sha256_hex(&block);

    let header = format!(
        "WARC/1.1\r\n\
         WARC-Type: {warc_type}\r\n\
         WARC-Record-ID: {record_id}\r\n\
         WARC-Date: {now}\r\n\
         WARC-Target-URI: {target_uri}\r\n\
         Content-Type: {content_type}\r\n\
         WARC-Payload-Digest: sha256:{payload_digest}\r\n\
         WARC-Block-Digest: sha256:{block_digest}\r\n\
         Content-Length: {}\r\n\r\n",
        block.len()
    );

    let mut bytes = Vec::with_capacity(header.len() + block.len() + 4);
    bytes.extend_from_slice(header.as_bytes());
    bytes.extend_from_slice(&block);
    bytes.extend_from_slice(b"\r\n\r\n");

    Ok(WarcRecordBytes { record_id, bytes })
}

fn write_gzip_member<W: Write>(writer: &mut W, record: &WarcRecordBytes) -> Result<u64> {
    let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
    encoder.write_all(&record.bytes)?;
    let compressed = encoder.finish()?;
    let len = compressed.len() as u64;
    writer.write_all(&compressed)?;
    Ok(len)
}

fn build_http_request_block(flow: &CompletedFlow) -> Vec<u8> {
    let method = if flow.method.is_empty() {
        "GET"
    } else {
        &flow.method
    };
    let version = default_http_version(&flow.request_http_version);

    let mut out = Vec::new();
    out.extend_from_slice(format!("{method} {} {version}\r\n", flow.url).as_bytes());
    append_headers(&mut out, &flow.request_headers);
    out.extend_from_slice(b"\r\n");
    out.extend_from_slice(&flow.request_body.bytes);
    out
}

fn build_http_response_block(flow: &CompletedFlow) -> Vec<u8> {
    let reason = if flow.reason.is_empty() {
        "OK"
    } else {
        &flow.reason
    };
    let version = default_http_version(&flow.response_http_version);

    let mut out = Vec::new();
    out.extend_from_slice(format!("{version} {} {reason}\r\n", flow.status_code).as_bytes());
    append_headers(&mut out, &flow.response_headers);
    out.extend_from_slice(b"\r\n");
    out.extend_from_slice(&flow.response_body.bytes);
    out
}

fn append_headers(out: &mut Vec<u8>, headers: &Headers) {
    for (key, values) in headers {
        for value in values {
            out.extend_from_slice(format!("{key}: {value}\r\n").as_bytes());
        }
    }
}

fn default_http_version(value: &str) -> &str {
    if value.is_empty() { "HTTP/1.1" } else { value }
}

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    hex::encode(digest)
}

fn sha256_file(path: &Path) -> Result<String> {
    let mut file =
        File::open(path).with_context(|| format!("open file for sha256 {}", path.display()))?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 1024 * 1024];

    loop {
        let read = file.read(&mut buf)?;
        if read == 0 {
            break;
        }
        hasher.update(&buf[..read]);
    }

    Ok(hex::encode(hasher.finalize()))
}

fn is_warc_gz(path: &Path) -> bool {
    path.file_name()
        .and_then(|s| s.to_str())
        .map(|s| s.ends_with(".warc.gz"))
        .unwrap_or(false)
}

fn safe_name(prefix: &str) -> String {
    let cleaned = prefix.trim_matches('/').replace('/', "-");
    if cleaned.is_empty() {
        "capture".to_string()
    } else {
        cleaned
    }
}

fn join_object_key(prefix: &str, filename: &str) -> String {
    let prefix = prefix.trim_matches('/');
    if prefix.is_empty() {
        filename.to_string()
    } else {
        format!("{prefix}/{filename}")
    }
}
