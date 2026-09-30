//! The harvester loop: durable capture reference → verified staged bytes →
//! validated WARC record → Parquet → capture-ID index → receipt → ACK.
//!
//! Nothing is ACKed until the Parquet file, its index entry and the receipt
//! are all durably committed. Replays resolve to the existing index entry and
//! re-emit an identical receipt; a replay with different bytes is quarantined.

use std::{
    collections::HashMap,
    sync::Arc,
    time::{Duration, Instant},
};

use async_nats::jetstream::{self, AckKind};
use futures_util::StreamExt;
use object_store::{ObjectStore, ObjectStoreExt, path::Path as ObjectPath};
use tokio::task::JoinSet;
use tracing::{error, info, warn};
use vcapture::capture::{CaptureReceipt, CaptureRef, ParquetLocation};

use crate::{
    batch::{CaptureRow, RowBatchWriter},
    config::HarvesterConfig,
    error::VnetError,
    index::{CaptureIndex, EVIDENCE_STORE, IndexCommit, IndexEntry},
    warc_record::{BuiltRecord, build_response_record},
};

const MAX_REFERENCE_BYTES: usize = 256 * 1024;
const DEPENDENCY_PAUSE: Duration = Duration::from_secs(2);
const INDEX_CONCURRENCY: usize = 32;

enum Verified {
    /// Already committed with the same bytes: re-emit the stored receipt.
    Replay(IndexEntry),
    Ready(Box<CaptureRef>, BuiltRecord),
}

struct Pending {
    row: u64,
    capture: CaptureRef,
    record: BuiltRecord,
    messages: Vec<jetstream::Message>,
}

pub struct Harvester {
    config: HarvesterConfig,
    js: jetstream::Context,
    staging: Arc<dyn ObjectStore>,
    staging_prefix: String,
    index: CaptureIndex,
    batch: RowBatchWriter,
    pending: Vec<Pending>,
    by_capture: HashMap<String, usize>,
    paused_until: Option<Instant>,
}

impl Harvester {
    pub fn new(
        config: HarvesterConfig,
        js: jetstream::Context,
        staging: Arc<dyn ObjectStore>,
        output: Arc<dyn ObjectStore>,
    ) -> Self {
        let prefix = config.staging_prefix.trim_matches('/');
        Self {
            index: CaptureIndex::new(output.clone(), &config.index_prefix),
            batch: RowBatchWriter::new(
                output,
                config.output_prefix.clone(),
                config.batch_max_rows,
                config.batch_max_bytes,
            ),
            staging_prefix: if prefix.is_empty() {
                String::new()
            } else {
                format!("{prefix}/")
            },
            staging,
            js,
            config,
            pending: Vec::new(),
            by_capture: HashMap::new(),
            paused_until: None,
        }
    }

    fn pause(&mut self) {
        self.paused_until = Some(Instant::now() + DEPENDENCY_PAUSE);
    }

    fn paused(&self) -> bool {
        self.paused_until
            .is_some_and(|until| Instant::now() < until)
    }

    /// Runs until `shutdown` resolves, then drains verifications, commits the
    /// pending batch and returns. Unfinished references are redelivered later.
    pub async fn run(
        mut self,
        shutdown: impl std::future::Future<Output = ()>,
    ) -> anyhow::Result<()> {
        let consumer = crate::ingest::consumer(&self.js, &self.config).await?;
        let mut messages = consumer
            .stream()
            .max_messages_per_batch(self.config.verify_concurrency.clamp(1, 64))
            .messages()
            .await?;
        let mut verifying: JoinSet<(jetstream::Message, Result<Verified, VnetError>)> =
            JoinSet::new();
        let mut flush_timer =
            tokio::time::interval(Duration::from_millis(self.config.batch_flush_interval_ms));
        flush_timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        tokio::pin!(shutdown);
        info!("vnet durable capture consumer ready");
        loop {
            let intake_open = verifying.len() < self.config.verify_concurrency
                && !self.batch.is_full()
                && !self.paused();
            tokio::select! {
                biased;
                _ = &mut shutdown => break,
                Some(joined) = verifying.join_next() => {
                    let (message, result) = joined?;
                    self.handle(message, result).await;
                }
                _ = flush_timer.tick() => {
                    if self.batch.pending_rows() > 0 {
                        self.commit().await;
                    }
                }
                message = messages.next(), if intake_open => {
                    let message = match message {
                        Some(Ok(message)) => message,
                        Some(Err(error)) => anyhow::bail!("capture stream error: {error}"),
                        None => anyhow::bail!("capture stream ended"),
                    };
                    let staging = self.staging.clone();
                    let index = self.index.clone();
                    let prefix = self.staging_prefix.clone();
                    let limits = (self.config.max_capture_bytes, self.config.missing_object_attempts);
                    verifying.spawn(async move {
                        let result = verify(&staging, &prefix, &index, &message, limits).await;
                        (message, result)
                    });
                }
            }
            if self.batch.is_full() {
                self.commit().await;
            }
        }
        info!(
            verifying = verifying.len(),
            pending = self.batch.pending_rows(),
            "vnet draining"
        );
        while let Some(joined) = verifying.join_next().await {
            let (message, result) = joined?;
            self.handle(message, result).await;
        }
        for _ in 0..3 {
            if self.batch.pending_rows() == 0 {
                break;
            }
            self.commit().await;
        }
        info!("vnet stopped");
        Ok(())
    }

    async fn handle(&mut self, message: jetstream::Message, result: Result<Verified, VnetError>) {
        match result {
            Ok(Verified::Replay(entry)) => {
                let receipt = entry.receipt(&self.index.key(&entry.capture_id));
                if self.publish_receipt(&receipt).await {
                    info!(capture_id = %entry.capture_id, "replayed capture resolved to existing record");
                    ack(&message, AckKind::Ack).await;
                } else {
                    ack(&message, AckKind::Nak(Some(DEPENDENCY_PAUSE))).await;
                }
            }
            Ok(Verified::Ready(capture, record)) => {
                if let Some(&position) = self.by_capture.get(&capture.capture_id) {
                    let pending = &mut self.pending[position];
                    if pending.capture.body.sha256 == capture.body.sha256 {
                        pending.messages.push(message);
                    } else {
                        self.quarantine(&message, &VnetError::Conflict(capture.capture_id.clone()))
                            .await;
                    }
                    return;
                }
                let row = self.batch.push(CaptureRow {
                    capture: (*capture).clone(),
                    warc_record_id: record.record_id.clone(),
                    warc_record: record.bytes.clone(),
                });
                self.by_capture
                    .insert(capture.capture_id.clone(), self.pending.len());
                self.pending.push(Pending {
                    row,
                    capture: *capture,
                    record,
                    messages: vec![message],
                });
            }
            Err(error) if error.is_permanent() => self.quarantine(&message, &error).await,
            Err(error) => {
                warn!(%error, "transient capture failure; will redeliver");
                self.pause();
                ack(&message, AckKind::Nak(Some(DEPENDENCY_PAUSE))).await;
            }
        }
    }

    /// Parquet → index → receipt → ACK for everything pending.
    async fn commit(&mut self) {
        let key = match self.batch.flush().await {
            Ok(Some(key)) => key,
            Ok(None) => return,
            Err(error) => {
                // Keep the batch; hold deliveries open and stop intake.
                error!(%error, "evidence store rejected Parquet batch; retrying");
                self.pause();
                for pending in &self.pending {
                    for message in &pending.messages {
                        ack(message, AckKind::Progress).await;
                    }
                }
                return;
            }
        };
        let committed = self.pending.len();
        let pending = std::mem::take(&mut self.pending);
        self.by_capture.clear();

        // Index entries, concurrently (bounded).
        let entries: Vec<IndexEntry> = pending
            .iter()
            .map(|p| IndexEntry {
                schema_version: 1,
                capture_id: p.capture.capture_id.clone(),
                fetch_key: p.capture.fetch_key.clone(),
                job_id: p.capture.job_id.clone(),
                attempt_id: p.capture.attempt_id.clone(),
                namespace: p.capture.namespace.clone(),
                payload_sha256: p.capture.body.sha256.clone(),
                payload_bytes: p.capture.body.size,
                warc_record_id: p.record.record_id.clone(),
                warc_record_sha256: p.record.sha256.clone(),
                warc_record_bytes: p.record.bytes.len() as u64,
                parquet: ParquetLocation {
                    store: EVIDENCE_STORE.into(),
                    key: key.clone(),
                    row: p.row,
                },
                committed_at: chrono::Utc::now(),
            })
            .collect();
        let index = self.index.clone();
        let outcomes: Vec<Result<IndexCommit, VnetError>> =
            futures_util::stream::iter(entries.clone())
                .map(|entry| {
                    let index = index.clone();
                    async move { index.create(&entry).await }
                })
                .buffered(INDEX_CONCURRENCY)
                .collect()
                .await;

        // Resolve each capture to the entry that is now authoritative.
        let mut committed_entries: Vec<(IndexEntry, &Pending)> = Vec::with_capacity(pending.len());
        for ((entry, outcome), item) in entries.into_iter().zip(outcomes).zip(&pending) {
            match outcome {
                Ok(IndexCommit::Created) => committed_entries.push((entry, item)),
                // Another replica or an earlier delivery won; our row is an orphan.
                Ok(IndexCommit::Existing(existing)) if existing.same_bytes(&item.capture) => {
                    committed_entries.push((*existing, item))
                }
                Ok(IndexCommit::Existing(_)) => {
                    let conflict = VnetError::Conflict(item.capture.capture_id.clone());
                    for message in &item.messages {
                        self.quarantine(message, &conflict).await;
                    }
                }
                Err(error) => {
                    // Parquet row is orphaned; redelivery re-commits and indexes it.
                    warn!(%error, "index commit failed; redelivering");
                    self.pause();
                    for message in &item.messages {
                        ack(message, AckKind::Nak(Some(DEPENDENCY_PAUSE))).await;
                    }
                }
            }
        }

        // Receipts: publish all, then await every persistence ACK.
        let mut in_flight = Vec::with_capacity(committed_entries.len());
        for (entry, item) in &committed_entries {
            let receipt = entry.receipt(&self.index.key(&entry.capture_id));
            let mut headers = async_nats::HeaderMap::new();
            headers.insert(
                "Nats-Msg-Id",
                format!("receipt-{}", receipt.capture_id).as_str(),
            );
            let publish = match serde_json::to_vec(&receipt) {
                Ok(payload) => self
                    .js
                    .publish_with_headers(
                        self.config.receipt_subject.clone(),
                        headers,
                        payload.into(),
                    )
                    .await
                    .ok(),
                Err(_) => None,
            };
            in_flight.push((publish, *item));
        }
        let mut receipt_failed = false;
        for (publish, item) in in_flight {
            let accepted = match publish {
                Some(ack_future) => ack_future.await.is_ok(),
                None => false,
            };
            // A failed receipt leaves the index committed: redelivery resolves
            // as a replay and re-emits it.
            let kind = if accepted {
                AckKind::Ack
            } else {
                receipt_failed = true;
                AckKind::Nak(Some(DEPENDENCY_PAUSE))
            };
            for message in &item.messages {
                ack(message, kind).await;
            }
        }
        if receipt_failed {
            warn!("receipt stream unavailable; affected captures will re-emit on redelivery");
            self.pause();
        }
        info!(rows = committed, parquet = %key, "committed capture batch");
    }

    async fn publish_receipt(&mut self, receipt: &CaptureReceipt) -> bool {
        let result = async {
            let mut headers = async_nats::HeaderMap::new();
            headers.insert(
                "Nats-Msg-Id",
                format!("receipt-{}", receipt.capture_id).as_str(),
            );
            self.js
                .publish_with_headers(
                    self.config.receipt_subject.clone(),
                    headers,
                    serde_json::to_vec(receipt)?.into(),
                )
                .await?
                .await?;
            Ok::<_, anyhow::Error>(())
        }
        .await;
        if result.is_err() {
            warn!(capture_id = %receipt.capture_id, "receipt stream unavailable; will re-emit on redelivery");
            self.pause();
        }
        result.is_ok()
    }

    async fn quarantine(&mut self, message: &jetstream::Message, reason: &VnetError) {
        let info = message.info().ok();
        let capture_id = serde_json::from_slice::<serde_json::Value>(&message.payload)
            .ok()
            .and_then(|v| {
                v.get("capture_id")
                    .and_then(|id| id.as_str())
                    .map(str::to_owned)
            });
        error!(%reason, capture_id = capture_id.as_deref().unwrap_or("-"), "quarantining capture reference");
        let record = serde_json::json!({
            "schema_version": 1,
            "reason": reason.to_string(),
            "capture_id": capture_id,
            "source_stream": info.as_ref().map(|i| i.stream.to_owned()),
            "source_sequence": info.as_ref().map(|i| i.stream_sequence),
            "payload_prefix": String::from_utf8_lossy(&message.payload[..message.payload.len().min(65_536)]),
        });
        let id = format!(
            "vnet-dlq-{}-{}",
            info.as_ref().map(|i| i.stream).unwrap_or("unknown"),
            info.as_ref().map(|i| i.stream_sequence).unwrap_or_default()
        );
        let mut headers = async_nats::HeaderMap::new();
        headers.insert("Nats-Msg-Id", id.as_str());
        let published = match serde_json::to_vec(&record) {
            Ok(payload) => match self
                .js
                .publish_with_headers(
                    self.config.dead_letter_subject.clone(),
                    headers,
                    payload.into(),
                )
                .await
            {
                Ok(ack_future) => ack_future.await.is_ok(),
                Err(_) => false,
            },
            Err(_) => false,
        };
        if published {
            ack(message, AckKind::Term).await;
        } else {
            self.pause();
            ack(message, AckKind::Nak(Some(DEPENDENCY_PAUSE))).await;
        }
    }
}

async fn ack(message: &jetstream::Message, kind: AckKind) {
    let result = match kind {
        AckKind::Ack => message.double_ack().await,
        other => message.ack_with(other).await,
    };
    if result.is_err() {
        warn!("could not acknowledge capture reference; it will be redelivered");
    }
}

async fn verify(
    staging: &Arc<dyn ObjectStore>,
    staging_prefix: &str,
    index: &CaptureIndex,
    message: &jetstream::Message,
    (max_capture_bytes, missing_object_attempts): (u64, i64),
) -> Result<Verified, VnetError> {
    if message.payload.len() > MAX_REFERENCE_BYTES {
        return Err(VnetError::InvalidMetadata(
            "capture reference too large".into(),
        ));
    }
    let capture: CaptureRef = serde_json::from_slice(&message.payload)
        .map_err(|e| VnetError::InvalidMetadata(e.to_string()))?;
    capture
        .validate()
        .map_err(|e| VnetError::InvalidMetadata(e.to_string()))?;

    if let Some(entry) = index.get(&capture.capture_id).await? {
        return if entry.same_bytes(&capture) {
            Ok(Verified::Replay(entry))
        } else {
            Err(VnetError::Conflict(capture.capture_id))
        };
    }
    if capture.body.size > max_capture_bytes {
        return Err(VnetError::CaptureTooLarge {
            capture_id: capture.capture_id,
            limit: max_capture_bytes,
        });
    }
    let path = ObjectPath::from(format!("{staging_prefix}{}", capture.body.key));
    let result = match staging.get(&path).await {
        Ok(result) => result,
        Err(object_store::Error::NotFound { .. }) => {
            let delivered = message.info().map(|i| i.delivered).unwrap_or(1);
            return Err(if delivered >= missing_object_attempts {
                VnetError::Corrupt("staged object is missing".into())
            } else {
                VnetError::MissingObject(capture.capture_id)
            });
        }
        Err(error) => return Err(VnetError::ObjectStore(error.to_string())),
    };
    let mut body = Vec::with_capacity(capture.body.size as usize);
    let mut stream = result.into_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|e| VnetError::ObjectStore(e.to_string()))?;
        if body.len() as u64 + chunk.len() as u64 > capture.body.size {
            return Err(VnetError::Corrupt(
                "staged object is larger than referenced".into(),
            ));
        }
        body.extend_from_slice(&chunk);
    }
    let record = build_response_record(&capture, &body)?;
    Ok(Verified::Ready(Box::new(capture), record))
}
