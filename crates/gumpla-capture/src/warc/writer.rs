use crate::frame::Headers;
use crate::session::CompletedFlow;
use anyhow::{Context, Result, anyhow};
use chrono::Utc;
use flate2::Compression;
use flate2::write::GzEncoder;
use sha2::{Digest, Sha256};
use std::fs::{self, File};
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use tracing::info;
use uuid::Uuid;

#[derive(Debug, Clone)]
pub struct WarcWriterConfig {
    pub output_dir: String,
    pub prefix: String,
    pub max_warc_bytes: u64,
}

pub struct WarcWriter {
    cfg: WarcWriterConfig,
    part: u64,
    current_path: Option<PathBuf>,
    current_file: Option<BufWriter<File>>,
    current_bytes: u64,
}

impl WarcWriter {
    pub fn new(cfg: WarcWriterConfig) -> Result<Self> {
        fs::create_dir_all(&cfg.output_dir)?;
        Ok(Self {
            cfg,
            part: 0,
            current_path: None,
            current_file: None,
            current_bytes: 0,
        })
    }

    pub fn write_flow(&mut self, flow: &CompletedFlow) -> Result<WarcWriteReceipt> {
        if flow.url.is_empty() {
            return Err(anyhow!("flow {} missing url", flow.flow_id));
        }

        self.ensure_open()?;

        let request = build_request_record(flow)?;
        let response = build_response_record(flow)?;
        let object_path = self
            .current_path
            .as_ref()
            .context("warc file is not open")?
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
            self.current_bytes - before
        };

        info!(session=%flow.session_id, flow=%flow.flow_id, url=%flow.url, bytes=written, path=%object_path.display(), "warc wrote flow");

        let _rolled_path = self.maybe_roll_after_flow()?;

        Ok(WarcWriteReceipt {
            object_key: object_path.to_string_lossy().to_string(),
            request_record_id: request.record_id,
            response_record_id: response.record_id,
            bytes_written: written,
        })
    }

    pub fn close(&mut self) -> Result<Option<PathBuf>> {
        self.roll()
    }

    fn ensure_open(&mut self) -> Result<()> {
        if self.current_file.is_none() {
            self.open_new_part()?;
        }

        Ok(())
    }

    fn open_new_part(&mut self) -> Result<()> {
        let stamp = Utc::now().format("%Y%m%dT%H%M%SZ");
        let name = format!("{}-{}-{:05}.warc.gz", self.cfg.prefix, stamp, self.part);
        let path = Path::new(&self.cfg.output_dir).join(name);
        let file = File::create(&path)?;

        self.current_path = Some(path.clone());
        self.current_file = Some(BufWriter::new(file));
        self.current_bytes = 0;
        info!(path=%path.display(), "warc open");
        Ok(())
    }

    fn maybe_roll_after_flow(&mut self) -> Result<Option<PathBuf>> {
        if self.cfg.max_warc_bytes > 0 && self.current_bytes >= self.cfg.max_warc_bytes {
            return self.roll();
        }

        Ok(None)
    }

    fn roll(&mut self) -> Result<Option<PathBuf>> {
        let Some(mut file) = self.current_file.take() else {
            return Ok(None);
        };
        file.flush()?;
        let path = self.current_path.take();
        self.current_bytes = 0;
        self.part += 1;

        if let Some(path) = &path {
            info!(path=%path.display(), "warc closed");
        }

        Ok(path)
    }
}

#[derive(Debug, Clone)]
pub struct WarcWriteReceipt {
    pub object_key: String,
    pub request_record_id: String,
    pub response_record_id: String,
    pub bytes_written: u64,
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

    let mut out = Vec::new();
    let headers_without_length = format!(
        "WARC/1.1\r\n\
         WARC-Type: {warc_type}\r\n\
         WARC-Record-ID: {record_id}\r\n\
         WARC-Date: {now}\r\n\
         WARC-Target-URI: {target_uri}\r\n\
         Content-Type: {content_type}\r\n\
         WARC-Payload-Digest: sha256:{payload_digest}\r\n\
         Content-Length: {}\r\n\r\n",
        block.len()
    );

    out.extend_from_slice(headers_without_length.as_bytes());
    out.extend_from_slice(&block);
    out.extend_from_slice(b"\r\n\r\n");

    let block_digest = sha256_hex(&block);
    // Rebuild with block digest before content length for better provenance.
    let mut final_out = Vec::new();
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
    final_out.extend_from_slice(header.as_bytes());
    final_out.extend_from_slice(&block);
    final_out.extend_from_slice(b"\r\n\r\n");

    Ok(WarcRecordBytes {
        record_id,
        bytes: final_out,
    })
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

