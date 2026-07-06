use std::{collections::HashMap, sync::Arc, time::Instant};

use anyhow::Result;
use chrono::Utc;
use serde_json::json;
use tokio::{
    sync::{Mutex, Semaphore, mpsc, oneshot},
    time::{Duration, sleep},
};
use tracing::{error, info, warn};
use url::Url;
use uuid::Uuid;

use crate::gumster::worker::CaptureCoreClient;

use super::{
    config::GumsterConfig,
    job::{FlowJob, JobRecord, JobResponse, JobStatus},
    worker::FlowWorkerClient,
};

#[derive(Clone)]
pub struct SchedulerHandle {
    tx: mpsc::Sender<SchedulerCommand>,
    records: Arc<Mutex<HashMap<String, JobRecord>>>,
}

impl SchedulerHandle {
    pub async fn enqueue(&self, flow_job: FlowJob) -> Result<JobResponse> {
        let job_id = Uuid::new_v4().to_string();
        let (reply_tx, reply_rx) = oneshot::channel();
        self.tx
            .send(SchedulerCommand::Enqueue {
                job_id: job_id.clone(),
                flow_job,
                reply: reply_tx,
            })
            .await?;
        Ok(reply_rx.await?)
    }

    pub async fn get(&self, job_id: &str) -> Option<JobRecord> {
        self.records.lock().await.get(job_id).cloned()
    }
}

pub struct Scheduler {
    cfg: GumsterConfig,
    floww: FlowWorkerClient,
    capw: CaptureCoreClient,
    nats: Option<async_nats::Client>,
    records: Arc<Mutex<HashMap<String, JobRecord>>>,
    rx: mpsc::Receiver<SchedulerCommand>,
    tx: mpsc::Sender<SchedulerCommand>,
    global_slots: Arc<Semaphore>,
    host_slots: Arc<Mutex<HashMap<String, Arc<Semaphore>>>>,
    host_next_allowed: Arc<Mutex<HashMap<String, Instant>>>,
}

enum SchedulerCommand {
    Enqueue {
        job_id: String,
        flow_job: FlowJob,
        reply: oneshot::Sender<JobResponse>,
    },
}

impl Scheduler {
    pub async fn new(cfg: GumsterConfig) -> Result<(Self, SchedulerHandle)> {
        let (tx, rx) = mpsc::channel(256);
        let records = Arc::new(Mutex::new(HashMap::new()));
        let nats = match &cfg.nats_url {
            Some(url) if !url.is_empty() => match async_nats::connect(url).await {
                Ok(client) => Some(client),
                Err(err) => {
                    warn!(%url, error = %err, "NATS unavailable; continuing without events");
                    None
                }
            },
            _ => None,
        };

        let capw = CaptureCoreClient::new(cfg.capture_core_url.clone());

        let scheduler = Self {
            floww: FlowWorkerClient::new(cfg.flow_worker_url.clone()),
            capw,
            global_slots: Arc::new(Semaphore::new(cfg.global_concurrency.max(1))),
            host_slots: Arc::new(Mutex::new(HashMap::new())),
            host_next_allowed: Arc::new(Mutex::new(HashMap::new())),
            records: records.clone(),
            rx,
            tx: tx.clone(),
            nats,
            cfg,
        };

        let handle = SchedulerHandle { tx, records };
        Ok((scheduler, handle))
    }

    pub async fn run(mut self) {
        info!("gumster scheduler started");
        while let Some(cmd) = self.rx.recv().await {
            match cmd {
                SchedulerCommand::Enqueue {
                    job_id,
                    flow_job,
                    reply,
                } => {
                    let record = JobRecord {
                        job_id: job_id.clone(),
                        status: JobStatus::Queued,
                        flow_job: flow_job.clone(),
                        queued_at: Utc::now(),
                        started_at: None,
                        finished_at: None,
                        result: None,
                        error: None,
                    };
                    self.records.lock().await.insert(job_id.clone(), record);

                    let _ = reply.send(JobResponse {
                        job_id: job_id.clone(),
                        status: JobStatus::Queued,
                    });

                    self.spawn_job(job_id, flow_job).await;
                }
            }
        }
    }

    async fn spawn_job(&self, job_id: String, flow_job: FlowJob) {
        let cfg = self.cfg.clone();
        let worker = self.floww.clone();
        let records = self.records.clone();
        let global_slots = self.global_slots.clone();
        let host_slots = self.host_slots.clone();
        let host_next_allowed = self.host_next_allowed.clone();
        let nats = self.nats.clone();

        tokio::spawn(async move {
            let _global_permit = match global_slots.acquire().await {
                Ok(permit) => permit,
                Err(err) => {
                    error!(%job_id, error = %err, "global scheduler semaphore closed");
                    return;
                }
            };

            let host = host_key(&flow_job).unwrap_or_else(|| "unknown".to_string());
            let host_slot = {
                let mut slots = host_slots.lock().await;
                slots
                    .entry(host.clone())
                    .or_insert_with(|| Arc::new(Semaphore::new(cfg.per_host_concurrency.max(1))))
                    .clone()
            };
            let _host_permit = match host_slot.acquire().await {
                Ok(permit) => permit,
                Err(err) => {
                    error!(%job_id, %host, error = %err, "host scheduler semaphore closed");
                    return;
                }
            };

            enforce_host_delay(&host, cfg.per_host_delay(), host_next_allowed).await;

            mark_running(&records, &job_id).await;
            publish(
                &nats,
                "gumshoe.job.started",
                json!({"job_id": job_id, "host": host}),
            )
            .await;

            let result = worker.run_flow(&flow_job).await;
            match result {
                Ok(value) => {
                    mark_finished(&records, &job_id, JobStatus::Succeeded, Some(value), None).await;
                    publish(
                        &nats,
                        "gumshoe.job.succeeded",
                        json!({"job_id": job_id, "host": host}),
                    )
                    .await;
                    info!(%job_id, %host, "flow job succeeded");
                }
                Err(err) => {
                    let message = err.to_string();
                    mark_finished(
                        &records,
                        &job_id,
                        JobStatus::Failed,
                        None,
                        Some(message.clone()),
                    )
                    .await;
                    publish(
                        &nats,
                        "gumshoe.job.failed",
                        json!({"job_id": job_id, "host": host, "error": message}),
                    )
                    .await;
                    warn!(%job_id, %host, error = %err, "flow job failed");
                }
            }
        });
    }
}

async fn enforce_host_delay(
    host: &str,
    delay: Duration,
    host_next_allowed: Arc<Mutex<HashMap<String, Instant>>>,
) {
    let wait = {
        let mut next = host_next_allowed.lock().await;
        let now = Instant::now();
        let allowed = next.entry(host.to_string()).or_insert(now);
        let wait = allowed.saturating_duration_since(now);
        *allowed = now + wait + delay;
        wait
    };

    if !wait.is_zero() {
        sleep(wait).await;
    }
}

fn host_key(job: &FlowJob) -> Option<String> {
    let url = job
        .start_url
        .as_ref()
        .or_else(|| job.steps.iter().find_map(|s| s.url.as_ref()))?;
    Url::parse(url)
        .ok()?
        .host_str()
        .map(|s| s.to_ascii_lowercase())
}

async fn mark_running(records: &Arc<Mutex<HashMap<String, JobRecord>>>, job_id: &str) {
    if let Some(record) = records.lock().await.get_mut(job_id) {
        record.status = JobStatus::Running;
        record.started_at = Some(Utc::now());
    }
}

async fn mark_finished(
    records: &Arc<Mutex<HashMap<String, JobRecord>>>,
    job_id: &str,
    status: JobStatus,
    result: Option<serde_json::Value>,
    error: Option<String>,
) {
    if let Some(record) = records.lock().await.get_mut(job_id) {
        record.status = status;
        record.finished_at = Some(Utc::now());
        record.result = result;
        record.error = error;
    }
}

async fn publish(client: &Option<async_nats::Client>, subject: &str, value: serde_json::Value) {
    let Some(client) = client else { return };
    let Ok(bytes) = serde_json::to_vec(&value) else {
        return;
    };
    if let Err(err) = client.publish(subject.to_string(), bytes.into()).await {
        warn!(%subject, error = %err, "failed to publish NATS event");
    }
}
