//! JetStream consumer that turns admitted `PageWork` into staged captures.
//!
//! vproxy executes work; it never schedules it. Jobs arrive from vdupe's
//! outbox; results leave as capture references (for vnet) or terminal
//! failures (for vdupe). A job is ACKed only after its capture reference has
//! been persisted by JetStream, which in turn happens only after the staged
//! body and manifest are committed. An HTTP 200 alone is never success.
use crate::{
    fetch::{Dependency, Fetcher, JobContext, JobError, Shared},
    instructions::{InstructionExecutor, PageExecutor},
    limits::{Counters, RateDecision},
};
use anyhow::{Context, Result, bail, ensure};
use async_nats::jetstream::{
    self, AckKind,
    consumer::{AckPolicy, PullConsumer, pull},
};
use async_trait::async_trait;
use chrono::Utc;
use futures_util::StreamExt;
use pingora::{server::ShutdownWatch, services::background::BackgroundService};
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use tokio::task::JoinSet;
use tokio_util::sync::CancellationToken;
use vcapture::{
    capture::{CaptureRef, FETCH_FAILURE_SCHEMA_VERSION, FailureCode, FetchFailure},
    page::PageWork,
};

const MAX_WORK_BYTES: usize = 64 * 1024;

#[derive(Default)]
pub struct Health {
    pub broker_connected: AtomicBool,
    pub draining: AtomicBool,
    paused_until: Mutex<Option<(Instant, Dependency)>>,
}

impl Health {
    pub fn pause(&self, dependency: Dependency, duration: Duration) {
        let until = Instant::now() + duration;
        let mut paused = self.paused_until.lock().unwrap();
        if paused.is_none_or(|(current, _)| current < until) {
            *paused = Some((until, dependency));
        }
    }

    pub fn paused(&self) -> Option<(Duration, Dependency)> {
        let (until, dependency) = (*self.paused_until.lock().unwrap())?;
        until
            .checked_duration_since(Instant::now())
            .map(|d| (d, dependency))
    }

    pub fn ready(&self) -> bool {
        self.broker_connected.load(Ordering::Relaxed)
            && !self.draining.load(Ordering::Relaxed)
            && self.paused().is_none()
    }
}

pub async fn connect(shared: &Shared) -> Result<jetstream::Context> {
    let nats = &shared.loaded.config.nats;
    let mut options = async_nats::ConnectOptions::new().name("vproxy");
    if let Some(path) = &nats.credentials_file {
        options = options
            .credentials_file(path)
            .await
            .context("load NATS credentials")?;
    } else if let Some(token) = &shared.loaded.nats_token {
        options = options.token(token.expose().to_owned());
    } else {
        ensure!(
            nats.allow_insecure_local
                && matches!(
                    nats.url.as_str(),
                    "nats://127.0.0.1:4222" | "nats://localhost:4222"
                ),
            "configure NATS credentials/token, or explicitly allow insecure loopback development"
        );
    }
    let client = options.connect(&nats.url).await.map_err(|_| {
        anyhow::anyhow!("NATS connection failed (endpoint and credentials omitted)")
    })?;
    let mut context = jetstream::new(client);
    context.set_timeout(Duration::from_secs(10));
    Ok(context)
}

/// vproxy never provisions streams; it refuses ones that could lose work.
pub async fn verify_stream(
    js: &jetstream::Context,
    subject: &str,
) -> Result<jetstream::stream::Stream> {
    let name = js
        .stream_by_subject(subject)
        .await
        .context("no stream for subject")?;
    let stream = js.get_stream(name).await?;
    let config = &stream.cached_info().config;
    ensure!(
        config.storage == jetstream::stream::StorageType::File
            && config.discard == jetstream::stream::DiscardPolicy::New
            && config.max_age.is_zero()
            && config.retention != jetstream::stream::RetentionPolicy::Interest,
        "stream for {subject} must be file-backed, discard-new, non-expiring and not interest-retained"
    );
    Ok(stream)
}

pub struct CaptureWorker {
    pub shared: Arc<Shared>,
    pub executor: Arc<dyn InstructionExecutor>,
    pub health: Arc<Health>,
}

impl CaptureWorker {
    pub fn new(shared: Arc<Shared>, health: Arc<Health>) -> Self {
        let executor = Arc::new(PageExecutor {
            fetcher: Fetcher {
                shared: shared.clone(),
            },
        });
        Self {
            shared,
            executor,
            health,
        }
    }

    async fn consumer(&self, js: &jetstream::Context) -> Result<PullConsumer> {
        let nats = &self.shared.loaded.config.nats;
        let stream = verify_stream(js, &nats.work_subject).await?;
        verify_stream(js, &nats.capture_subject).await?;
        verify_stream(js, &nats.failure_subject).await?;
        let consumer: PullConsumer = stream
            .get_or_create_consumer(
                &nats.consumer_name,
                pull::Config {
                    durable_name: Some(nats.consumer_name.clone()),
                    filter_subject: nats.work_subject.clone(),
                    ack_policy: AckPolicy::Explicit,
                    ack_wait: Duration::from_secs(nats.ack_wait_seconds),
                    max_deliver: -1,
                    max_ack_pending: nats.max_ack_pending,
                    ..Default::default()
                },
            )
            .await?;
        let config = &consumer.cached_info().config;
        ensure!(
            config.ack_policy == AckPolicy::Explicit && config.filter_subject == nats.work_subject,
            "existing vproxy consumer is incompatible"
        );
        Ok(consumer)
    }

    async fn run(&self, shutdown: &mut ShutdownWatch) -> Result<()> {
        let js = connect(&self.shared).await?;
        let consumer = self.consumer(&js).await?;
        self.health.broker_connected.store(true, Ordering::Relaxed);
        let batch = self.shared.loaded.config.limits.max_in_flight.clamp(1, 16);
        let mut messages = consumer
            .stream()
            .max_messages_per_batch(batch)
            .messages()
            .await?;
        let mut tasks = JoinSet::new();
        let cancel = CancellationToken::new();
        tracing::info!(namespace = %self.shared.loaded.config.namespace, "vproxy capture worker ready");
        let result: Result<()> = loop {
            while tasks.try_join_next().is_some() {}
            if *shutdown.borrow() {
                break Ok(());
            }
            // Backpressure: a failing object store or broker stops intake.
            if let Some((wait, dependency)) = self.health.paused() {
                tracing::warn!(
                    ?dependency,
                    wait_ms = wait.as_millis() as u64,
                    "dependency unavailable; intake paused"
                );
                tokio::select! {
                    _ = tokio::time::sleep(wait) => continue,
                    _ = shutdown.changed() => break Ok(()),
                }
            }
            let permit = tokio::select! {
                permit = self.shared.limits.global.clone().acquire_owned() => permit.expect("never closed"),
                _ = shutdown.changed() => break Ok(()),
            };
            let message = tokio::select! {
                message = messages.next() => message,
                _ = shutdown.changed() => break Ok(()),
            };
            let message = match message {
                Some(Ok(message)) => message,
                Some(Err(error)) => break Err(anyhow::anyhow!("work stream error: {error}")),
                None => break Err(anyhow::anyhow!("work stream ended")),
            };
            let shared = self.shared.clone();
            let executor = self.executor.clone();
            let health = self.health.clone();
            let js = js.clone();
            let cancel = cancel.child_token();
            tasks.spawn(async move {
                let _permit = permit;
                Counters::add(&shared.limits.counters.in_flight, 1);
                handle(&shared, executor.as_ref(), &health, &js, message, cancel).await;
                shared
                    .limits
                    .counters
                    .in_flight
                    .fetch_sub(1, Ordering::Relaxed);
            });
        };

        // Drain: finish in-flight captures inside the grace window, then
        // cancel the rest (they NAK and are redelivered to another instance).
        self.health.draining.store(true, Ordering::Relaxed);
        let drain = Duration::from_secs(self.shared.loaded.config.limits.drain_seconds)
            .saturating_sub(Duration::from_secs(1));
        tracing::info!(in_flight = tasks.len(), "vproxy draining");
        let finished =
            tokio::time::timeout(drain, async { while tasks.join_next().await.is_some() {} }).await;
        if finished.is_err() {
            tracing::warn!(
                remaining = tasks.len(),
                "drain window expired; cancelling in-flight captures"
            );
            cancel.cancel();
            let _ = tokio::time::timeout(Duration::from_millis(800), async {
                while tasks.join_next().await.is_some() {}
            })
            .await;
        }
        result
    }
}

#[async_trait]
impl BackgroundService for CaptureWorker {
    async fn start(&self, mut shutdown: ShutdownWatch) {
        loop {
            match self.run(&mut shutdown).await {
                Ok(()) => {
                    tracing::info!("vproxy capture worker stopped");
                    return;
                }
                Err(error) => {
                    self.health.broker_connected.store(false, Ordering::Relaxed);
                    tracing::warn!(%error, "capture worker lost its broker; reconnecting");
                    tokio::select! {
                        _ = tokio::time::sleep(Duration::from_secs(2)) => {}
                        _ = shutdown.changed() => return,
                    }
                }
            }
        }
    }
}

enum Disposition {
    Ack,
    Nak(Duration),
    Term,
}

async fn handle(
    shared: &Shared,
    executor: &dyn InstructionExecutor,
    health: &Health,
    js: &jetstream::Context,
    message: jetstream::Message,
    cancel: CancellationToken,
) {
    // Keep the delivery alive while a large capture streams.
    let heartbeat = {
        let message = message.clone();
        let every = Duration::from_secs(shared.loaded.config.nats.ack_wait_seconds / 3)
            .max(Duration::from_secs(1));
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(every).await;
                let _ = message.ack_with(AckKind::Progress).await;
            }
        })
    };
    let disposition = process(shared, executor, health, js, &message, cancel).await;
    heartbeat.abort();
    let result = match disposition {
        Disposition::Ack => message.double_ack().await,
        Disposition::Nak(delay) => message.ack_with(AckKind::Nak(Some(delay))).await,
        Disposition::Term => message.ack_with(AckKind::Term).await,
    };
    if result.is_err() {
        tracing::warn!("could not acknowledge work message; it will be redelivered");
    }
}

async fn publish(js: &jetstream::Context, subject: &str, id: &str, payload: Vec<u8>) -> Result<()> {
    let mut headers = async_nats::HeaderMap::new();
    headers.insert("Nats-Msg-Id", id);
    js.publish_with_headers(subject.to_owned(), headers, payload.into())
        .await?
        .await?;
    Ok(())
}

pub(crate) async fn publish_capture(
    shared: &Shared,
    js: &jetstream::Context,
    capture: &CaptureRef,
) -> Result<()> {
    publish(
        js,
        &shared.loaded.config.nats.capture_subject,
        &format!("capture-{}", capture.capture_id),
        serde_json::to_vec(capture)?,
    )
    .await
}

async fn publish_failure(
    shared: &Shared,
    js: &jetstream::Context,
    work: &PageWork,
    attempt_id: &str,
    code: FailureCode,
    detail: &str,
) -> Result<()> {
    let failure = FetchFailure {
        schema_version: FETCH_FAILURE_SCHEMA_VERSION,
        fetch_key: work.fetch_key.clone(),
        capture_id: work.capture_id.clone(),
        job_id: work.job_id.clone(),
        attempt_id: attempt_id.to_owned(),
        code,
        detail: detail.chars().take(500).collect(),
        failed_at: Utc::now(),
    };
    failure.validate()?;
    publish(
        js,
        &shared.loaded.config.nats.failure_subject,
        &format!("failure-{}", work.job_id),
        serde_json::to_vec(&failure)?,
    )
    .await
}

async fn terminal(
    shared: &Shared,
    health: &Health,
    js: &jetstream::Context,
    work: &PageWork,
    attempt_id: &str,
    code: FailureCode,
    detail: &str,
) -> Disposition {
    Counters::add(&shared.limits.counters.terminal_failures, 1);
    tracing::warn!(capture_id = %work.capture_id, ?code, detail, "page fetch failed terminally");
    match publish_failure(shared, js, work, attempt_id, code, detail).await {
        Ok(()) => Disposition::Term,
        Err(_) => {
            health.pause(
                Dependency::Broker,
                Duration::from_secs(shared.loaded.config.limits.dependency_pause_seconds),
            );
            Disposition::Nak(Duration::from_secs(
                shared.loaded.config.limits.dependency_pause_seconds,
            ))
        }
    }
}

async fn deliver_capture(
    shared: &Shared,
    health: &Health,
    js: &jetstream::Context,
    capture: &CaptureRef,
) -> Disposition {
    match publish_capture(shared, js, capture).await {
        Ok(()) => Disposition::Ack,
        Err(_) => {
            // The manifest is committed; redelivery republishes it without refetching.
            let pause = Duration::from_secs(shared.loaded.config.limits.dependency_pause_seconds);
            health.pause(Dependency::Broker, pause);
            tracing::warn!(capture_id = %capture.capture_id, "capture stream rejected reference; will republish");
            Disposition::Nak(pause)
        }
    }
}

async fn process(
    shared: &Shared,
    executor: &dyn InstructionExecutor,
    health: &Health,
    js: &jetstream::Context,
    message: &jetstream::Message,
    cancel: CancellationToken,
) -> Disposition {
    let attempt = message
        .info()
        .map(|info| info.delivered.max(1) as u64)
        .unwrap_or(1);
    let work = (|| -> Result<PageWork> {
        ensure!(
            message.payload.len() <= MAX_WORK_BYTES,
            "work envelope too large"
        );
        let work: PageWork = serde_json::from_slice(&message.payload)?;
        work.validate()?;
        if work.namespace != shared.loaded.config.namespace {
            bail!("work namespace does not match this vproxy");
        }
        Ok(work)
    })();
    let work = match work {
        Ok(work) => work,
        Err(error) => {
            // Cannot attribute a failure without valid identity; vdupe is the
            // only trusted publisher on this subject, so this is a bug or attack.
            tracing::error!(%error, "discarding invalid page work envelope");
            return Disposition::Term;
        }
    };
    Counters::add(&shared.limits.counters.jobs_started, 1);
    let attempt_id = uuid::Uuid::now_v7().simple().to_string();
    let pause = Duration::from_secs(shared.loaded.config.limits.dependency_pause_seconds);

    // Stored-result reuse: a committed manifest means this observation was
    // already captured (e.g. crash after commit, before ACK). Never refetch.
    match shared.staging.existing_manifest(&work.capture_id).await {
        Ok(Some(existing)) => {
            Counters::add(&shared.limits.counters.captures_reused, 1);
            return deliver_capture(shared, health, js, &existing).await;
        }
        Ok(None) => {}
        Err(_) => {
            health.pause(Dependency::Storage, pause);
            return Disposition::Nak(pause);
        }
    }

    let job = &work.job;
    let config = &shared.loaded.config;
    let (Some(target), Some(limiter)) = (
        config.targets.get(&job.target),
        shared.limits.targets.get(&job.target),
    ) else {
        return terminal(
            shared,
            health,
            js,
            &work,
            &attempt_id,
            FailureCode::UnknownTarget,
            "target alias is not configured",
        )
        .await;
    };
    let Some(profile) = config.user_agent_profiles.get(&job.user_agent_profile) else {
        return terminal(
            shared,
            health,
            js,
            &work,
            &attempt_id,
            FailureCode::UnknownUserAgentProfile,
            "user-agent profile is not configured",
        )
        .await;
    };
    let Some(policy) = config.capture_policies.get(&job.capture_policy) else {
        return terminal(
            shared,
            health,
            js,
            &work,
            &attempt_id,
            FailureCode::UnknownCapturePolicy,
            "capture policy is not configured",
        )
        .await;
    };
    let Some(template) = shared.loaded.templates.get(&job.instruction) else {
        return terminal(
            shared,
            health,
            js,
            &work,
            &attempt_id,
            FailureCode::UnsupportedInstruction,
            "instruction template/revision is not pinned here",
        )
        .await;
    };

    if let Some(remaining) = limiter.cooldown_remaining() {
        return Disposition::Nak(remaining);
    }
    let _target_permit = tokio::select! {
        permit = limiter.acquire() => permit,
        _ = cancel.cancelled() => return Disposition::Nak(Duration::from_secs(1)),
    };
    match limiter.reserve_rate() {
        RateDecision::Wait(wait) if !wait.is_zero() => tokio::time::sleep(wait).await,
        RateDecision::Wait(_) => {}
        RateDecision::Defer(delay) => return Disposition::Nak(delay),
    }

    let ctx = JobContext {
        work: &work,
        target,
        profile,
        policy,
        attempt_id: attempt_id.clone(),
        attempt,
        cancel,
    };
    match executor.execute(template, &ctx).await {
        Ok(capture) => {
            if capture.attempt_id == attempt_id {
                Counters::add(&shared.limits.counters.captures_staged, 1);
                Counters::add(&shared.limits.counters.bytes_staged, capture.body.size);
            } else {
                Counters::add(&shared.limits.counters.captures_reused, 1);
            }
            tracing::info!(
                capture_id = %capture.capture_id,
                status = capture.status,
                bytes = capture.body.size,
                "capture staged"
            );
            deliver_capture(shared, health, js, &capture).await
        }
        Err(JobError::Terminal(code, detail)) => {
            terminal(shared, health, js, &work, &attempt_id, code, &detail).await
        }
        Err(JobError::Retry {
            delay,
            reason,
            exhausted,
            dependency,
        }) => {
            if let Some(dependency) = dependency {
                health.pause(dependency, pause);
            }
            if attempt >= u64::from(policy.max_attempts) {
                let detail = format!("{reason} (after {attempt} attempts)");
                return terminal(shared, health, js, &work, &attempt_id, exhausted, &detail).await;
            }
            Counters::add(&shared.limits.counters.retries, 1);
            tracing::info!(capture_id = %work.capture_id, attempt, reason, delay_ms = delay.as_millis() as u64, "page fetch will retry");
            Disposition::Nak(delay)
        }
        Err(JobError::Cancelled) => Disposition::Nak(Duration::from_secs(1)),
    }
}
